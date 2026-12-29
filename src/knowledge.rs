//! The knowledge base of a repository: short entries about its code, one markdown file
//! each, under `docs/knowledge/`. An entry `x.md` holds its children in a directory `x/`,
//! so the store is a tree, and the `knowledge` tool serves it in bounded pages the way the
//! `conversation` tool serves the conversation tree.
//!
//! The files are the store: nothing is cached between calls, so an entry written by a turn
//! is read by the next one. An entry is read by its metadata, whatever else its file holds,
//! since an agent may have changed one by the shell; the layout is checked by `check` alone,
//! so the layout and the formatter stay one fixed point without the store refusing to read a
//! file that drifted from it.
//!
//! What a turn may do here follows its mode: a commit turn records, changes and removes
//! entries, and each change is staged so that the turn's own commit carries it, while a
//! feedback turn only reads, since its work is discarded when it ends.

#[cfg(test)]
pub(crate) mod test_support;

use std::collections::BTreeMap;

/// Where the store lives, relative to the repository root.
pub(crate) const DIR: &str = "docs/knowledge";
/// Entries listed on one page of `toc`.
const TOC_PAGE: usize = 30;
/// Entries `read` returns at once.
const READ_MAX_IDS: usize = 10;
/// Entries `search` returns at once.
const SEARCH_MAX_HITS: usize = 20;
/// Characters a title, a summary and a body hold.
const TITLE_MAX: usize = 60;
const SUMMARY_MAX: usize = 200;
/// Length a body aims for, not a limit.
const BODY_TARGET: usize = 2000;
pub(crate) const BODY_HINT: usize = 3000;
/// Hard ceiling, so that one runaway entry cannot swamp a `read` of ten.
pub(crate) const BODY_MAX: usize = 5000;
/// Characters one segment of an id holds.
const NAME_MAX: usize = 32;
/// Faults `check` lists at once.
pub(crate) const CHECK_MAX_PROBLEMS: usize = 40;
/// Times staging waits for another git process to release the index.
const INDEX_LOCK_TRIES: u32 = 20;
pub(crate) const INDEX_LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// What a turn may do with the store; a feedback turn only reads it, its copy is not the repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    Read,
    Write,
}

/// One entry of the knowledge base.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) title: String,
    pub(crate) summary: String,
    pub(crate) refs: Vec<String>,
    pub(crate) body: String,
}

impl Entry {
    /// The entry `text` holds: a title and a summary in its metadata block, the rest is the body.
    fn parse(text: &str) -> Result<Self, String> {
        let (metadata, body) = crate::util::text::split_metadata(text);
        if metadata.is_empty() {
            return Err("it has no metadata block".to_string());
        }
        let mut title = None;
        let mut summary = None;
        let mut refs = Vec::new();
        for (key, value) in crate::util::text::key_values(metadata) {
            match key {
                "title" => title = Some(value.to_string()),
                "summary" => summary = Some(value.to_string()),
                "refs" => {
                    refs = value
                        .split(',')
                        .map(str::trim)
                        .filter(|reference| !reference.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                _ => {}
            }
        }
        Ok(Self {
            title: title.ok_or("it has no title")?,
            summary: summary.ok_or("it has no summary")?,
            refs,
            body: body.trim().to_string(),
        })
    }

    /// The file this entry is written as, in the formatter's layout.
    pub(crate) fn render(&self) -> Result<String, String> {
        let mut out = String::from("---\n");
        out.push_str(&format!("title: {}\n", self.title));
        out.push_str(&format!("summary: {}\n", self.summary));
        if !self.refs.is_empty() {
            out.push_str(&format!("refs: {}\n", self.refs.join(", ")));
        }
        out.push_str("---\n");
        if !self.body.is_empty() {
            out.push_str(&format!("\n{}\n", self.body));
        }
        crate::markdown_format::format_markdown(&out)
    }

    /// Whether `text` is the file this entry is written as. The error is a problem only to
    /// `check`, which reports it, and to `write` with only its id, which lays the entry out
    /// again; the store reads a drifted entry all the same.
    fn is_written_as(&self, text: &str) -> Result<(), String> {
        if self.render()?.trim_end() != text.trim_end() {
            return Err("its layout is not the one Explorer writes".to_string());
        }
        Ok(())
    }
}

/// One id of the store: an entry file, or a directory that holds no entry of its own.
enum Node {
    Bare,
    File {
        text: String,
        entry: Result<Entry, String>,
    },
}

/// Everything under `docs/knowledge/`, by id, read when the tool is called.
pub(crate) struct Store {
    root: camino::Utf8PathBuf,
    nodes: BTreeMap<String, Node>,
    /// What the walk passed over, as paths from the repository root: files that are no entry
    /// and directories that are no id, which have no id to reach them by.
    strays: Vec<std::path::PathBuf>,
}

impl Store {
    /// Reads the store of `root`, empty when it is missing or reached through a link.
    pub(crate) fn load(root: &camino::Utf8Path) -> Self {
        let dir = root.join(DIR);
        let mut store = Self {
            root: root.to_owned(),
            nodes: BTreeMap::new(),
            strays: Vec::new(),
        };
        if is_real_dir(&root.join("docs")) && is_real_dir(&dir) {
            store.walk(&dir, "");
        }
        store.strays.sort();
        store
    }

    /// Adds the entries under `dir` with id prefix `prefix`, recording what is no entry as a
    /// stray. False when `dir` cannot be read: its caller records the stray, except for the
    /// store root, which is not a thing to remove.
    fn walk(&mut self, dir: &camino::Utf8Path, prefix: &str) -> bool {
        let Ok(read) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in read.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                self.stray(&entry.path());
                continue;
            };
            let path = dir.join(name);
            if kind.is_symlink() {
                self.stray(path.as_std_path());
            } else if kind.is_dir() && is_segment(name) {
                let id = joined(prefix, name);
                if self.walk(&path, &id) {
                    self.insert_dir(&id);
                } else {
                    self.stray(path.as_std_path());
                }
            } else if kind.is_dir() {
                // Removing the directory removes what it holds, so it is named alone.
                self.stray(path.as_std_path());
            } else if kind.is_file()
                && let Some(stem) = name.strip_suffix(".md")
                && is_segment(stem)
            {
                let (text, entry) = match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        let entry = Entry::parse(&text);
                        (text, entry)
                    }
                    Err(error) => (String::new(), Err(format!("it cannot be read: {error}"))),
                };
                self.nodes
                    .insert(joined(prefix, stem), Node::File { text, entry });
            } else {
                self.stray(path.as_std_path());
            }
        }
        true
    }

    /// Records `path` as something the store does not hold, so `check` can name it to remove.
    fn stray(&mut self, path: &std::path::Path) {
        let relative = path.strip_prefix(self.root.as_std_path()).unwrap_or(path);
        self.strays.push(relative.to_path_buf());
    }

    /// Records the directory `id`, never replacing an entry file of the same id.
    fn insert_dir(&mut self, id: &str) {
        self.nodes.entry(id.to_string()).or_insert(Node::Bare);
    }

    /// The ids whose parent is `parent`, in id order.
    pub(crate) fn children(&self, parent: Option<&str>) -> Vec<&str> {
        self.nodes
            .keys()
            .filter(|id| parent_of(id) == parent)
            .map(String::as_str)
            .collect()
    }

    /// The parsed entries in id order, including those not laid out by Explorer (search reads them).
    fn entries(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.nodes.iter().filter_map(|(id, node)| match node {
            Node::File {
                entry: Ok(entry), ..
            } => Some((id.as_str(), entry)),
            Node::Bare | Node::File { .. } => None,
        })
    }

    /// The entry `id` names, or why the file it names is not one.
    pub(crate) fn entry(&self, id: &str) -> Result<&Entry, String> {
        match self.nodes.get(id) {
            Some(Node::File { entry, .. }) => entry.as_ref().map_err(|error| error.clone()),
            Some(Node::Bare) => Err("it has no entry file".to_string()),
            None => Err("no such entry".to_string()),
        }
    }

    /// Whether the file of `id` is laid out the way Explorer writes it, which `write` fixes.
    pub(crate) fn in_layout(&self, id: &str) -> bool {
        match self.nodes.get(id) {
            Some(Node::File { text, entry }) => entry
                .as_ref()
                .is_ok_and(|entry| entry.is_written_as(text).is_ok()),
            Some(Node::Bare) | None => true,
        }
    }

    /// One line about `id`, as a `toc` page lists it.
    fn describe(&self, id: &str) -> String {
        let mut line = match self.entry(id) {
            Ok(entry) => format!("{id}: {} — {}", entry.title, entry.summary),
            Err(error) => format!("{id}: (malformed: {error})"),
        };
        let children = self.children(Some(id)).len();
        match children {
            0 => {}
            1 => line.push_str(" (1 child)"),
            count => line.push_str(&format!(" ({count} children)")),
        }
        line
    }

    /// The entries under `parent`, one page of them, and the paging that surrounds it.
    fn level_page(&self, parent: Option<&str>, page: usize) -> (Vec<String>, usize, usize) {
        let children = self.children(parent);
        let pages = children.len().div_ceil(TOC_PAGE).max(1);
        let page = page.clamp(1, pages);
        let lines = children
            .iter()
            .skip((page - 1) * TOC_PAGE)
            .take(TOC_PAGE)
            .map(|id| format!("- {}\n", self.describe(id)))
            .collect();
        (lines, page, pages)
    }

    fn toc(&self, id: Option<&str>, page: usize) -> Result<String, String> {
        let Some(id) = id else {
            if self.nodes.is_empty() {
                return Ok("No knowledge recorded yet.\n".to_string());
            }
            let (lines, page, pages) = self.level_page(None, page);
            let total = self.children(None).len();
            let mut out = format!(
                "Knowledge base: {total} entries at the top level (page {page} of {pages}). \
                 Use `toc` with an id to look inside one, or `search` to find an entry.\n\n"
            );
            out.extend(lines);
            if page < pages {
                out.push_str(&format!("\nMore entries: toc page={}\n", page + 1));
            }
            return Ok(out);
        };
        if !self.nodes.contains_key(id) {
            return Err(format!("unknown knowledge id: {id}"));
        }
        let mut out = match self.entry(id) {
            Ok(entry) => {
                let mut block = format!("{id}: {} — {}\n", entry.title, entry.summary);
                if !entry.refs.is_empty() {
                    block.push_str(&format!("refs: {}\n", entry.refs.join(", ")));
                }
                block
            }
            Err(error) => format!("{id}: (malformed: {error})\n"),
        };
        let (lines, page, pages) = self.level_page(Some(id), page);
        match lines.len() {
            0 => out.push_str("\nNo children.\n"),
            _ => {
                out.push_str(&format!("\nChildren (page {page} of {pages}):\n"));
                out.extend(lines);
                if page < pages {
                    out.push_str(&format!("\nMore entries: toc id={id} page={}\n", page + 1));
                }
            }
        }
        Ok(out)
    }

    fn read(&self, ids: &[&str]) -> Result<String, String> {
        if ids.is_empty() {
            return Err("name at least one id".to_string());
        }
        if ids.len() > READ_MAX_IDS {
            return Err(format!("read at most {READ_MAX_IDS} ids at once"));
        }
        // An id is a key of the store, so nothing outside it is ever opened.
        let mut out = String::new();
        for id in ids {
            if !self.nodes.contains_key(*id) {
                out.push_str(&format!("# {id}\n\n(no such entry)\n"));
                continue;
            }
            let entry = match self.entry(id) {
                Ok(entry) => entry,
                Err(error) => {
                    out.push_str(&format!("# {id}\n\n(malformed: {error})\n"));
                    continue;
                }
            };
            out.push_str(&format!("# {id}: {}\n\n{}\n", entry.title, entry.summary));
            if !entry.refs.is_empty() {
                out.push_str(&format!("\nrefs: {}\n", entry.refs.join(", ")));
            }
            if !entry.body.is_empty() {
                out.push_str(&format!("\n{}\n", entry.body));
            }
            let children = self.children(Some(id));
            if !children.is_empty() {
                out.push_str(&format!("\nChildren: {}\n", children.join(", ")));
            }
        }
        Ok(out)
    }

    pub(crate) fn search(&self, query: &str) -> Result<String, String> {
        use crate::util::fuzzy::Kind;
        let query = query.trim();
        if query.is_empty() {
            return Err("the query is empty".to_string());
        }
        let mut hits: Vec<&str> = Vec::new();
        let ranked = crate::util::fuzzy::ranked(
            Kind::Plain,
            query,
            self.entries()
                .map(|(id, entry)| (id, format!("{id} {} {}", entry.title, entry.summary))),
        );
        hits.extend(ranked.unwrap_or_default());
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        for (id, entry) in self.entries() {
            if hits.contains(&id) {
                continue;
            }
            let body = entry.body.to_lowercase();
            if words.iter().all(|word| body.contains(word.as_str())) {
                hits.push(id);
            }
        }
        hits.truncate(SEARCH_MAX_HITS);
        if hits.is_empty() {
            return Ok(format!(
                "Nothing in the knowledge base matches \"{query}\".\n"
            ));
        }
        // A page that came out full may have cut the rest of the matches.
        let more = hits.len() == SEARCH_MAX_HITS;
        let noun = if hits.len() == 1 { "entry" } else { "entries" };
        let mut out = format!("{query}: {} {noun}\n\n", hits.len());
        for id in hits {
            out.push_str(&format!("- {}\n", self.describe(id)));
        }
        if more {
            out.push_str(&format!(
                "\nAt least {SEARCH_MAX_HITS} matches: narrow the query to see the rest.\n"
            ));
        }
        Ok(out)
    }

    /// What is wrong with the store, one page of the problems at a time.
    fn check(&self, page: usize) -> Result<String, String> {
        let mut problems: Vec<String> = Vec::new();
        let mut symbols: Vec<(String, String)> = Vec::new();
        for (id, node) in &self.nodes {
            if let Err(error) = self.entry(id) {
                let children = self.children(Some(id)).len();
                let more = match (matches!(node, Node::Bare), children) {
                    (true, 1) => " (1 child)".to_string(),
                    (true, count) if count > 1 => format!(" ({count} children)"),
                    _ => String::new(),
                };
                problems.push(format!("- {id}: (malformed: {error}){more}"));
            } else if !self.in_layout(id) {
                problems.push(format!(
                    "- {id}: not laid out as Explorer writes it; `write` it with only its id to \
                     lay it out again"
                ));
            }
        }
        for stray in &self.strays {
            // Escaped when not UTF-8: a lossy name could not be handed to `rm`.
            let name = match stray.to_str() {
                Some(name) => name.to_string(),
                None => format!("{stray:?}"),
            };
            problems.push(format!(
                "- {name}: nothing of the store holds this, so no id names it; remove it"
            ));
        }
        for (id, entry) in self.entries() {
            if entry.refs.is_empty() {
                problems.push(format!(
                    "- {id}: no refs, so nothing names the code it describes"
                ));
                continue;
            }
            for reference in &entry.refs {
                match is_path(reference) {
                    true if !self.root.join(reference).exists() => {
                        problems.push(missing_path(id, reference))
                    }
                    true => {}
                    false => symbols.push((id.to_string(), reference.clone())),
                }
            }
        }
        for (id, missing) in self.missing_symbols(&symbols)? {
            for name in missing {
                problems.push(format!("- {id}: refs {name}, which no file holds"));
            }
        }
        if self.nodes.is_empty() && self.strays.is_empty() {
            return Ok("No knowledge recorded yet.\n".to_string());
        }
        if problems.is_empty() {
            let noun = if self.nodes.len() == 1 {
                "entry"
            } else {
                "entries"
            };
            return Ok(format!(
                "The knowledge base checks out: {} {noun}, none with a problem.\n",
                self.nodes.len()
            ));
        }
        let pages = problems.len().div_ceil(CHECK_MAX_PROBLEMS).max(1);
        let page = page.clamp(1, pages);
        let mut out = format!(
            "Knowledge check: {} problem{} (page {page} of {pages}).\n\n",
            problems.len(),
            if problems.len() == 1 { "" } else { "s" }
        );
        for problem in problems
            .iter()
            .skip((page - 1) * CHECK_MAX_PROBLEMS)
            .take(CHECK_MAX_PROBLEMS)
        {
            out.push_str(problem);
            out.push('\n');
        }
        if page < pages {
            out.push_str(&format!("\nMore problems: check page={}\n", page + 1));
        }
        Ok(out)
    }

    /// The symbol refs of `symbols` that no file of the tree holds, grouped by id, in one `git grep`.
    fn missing_symbols(
        &self,
        symbols: &[(String, String)],
    ) -> Result<Vec<(String, Vec<String>)>, String> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        let mut names: Vec<&str> = symbols
            .iter()
            .map(|(_, reference)| symbol_name(reference))
            .collect();
        names.sort();
        names.dedup();
        let held = grep_symbols(&self.root, &names)?;
        let mut missing: Vec<(String, Vec<String>)> = Vec::new();
        for (id, reference) in symbols {
            if held.iter().any(|name| name == symbol_name(reference)) {
                continue;
            }
            match missing.iter_mut().find(|(group, _)| group == id) {
                Some((_, group)) => group.push(reference.clone()),
                None => missing.push((id.clone(), vec![reference.clone()])),
            }
        }
        Ok(missing)
    }
}

/// Whether a reference names a file rather than a symbol: it holds a separator or an extension.
fn is_path(reference: &str) -> bool {
    reference.contains('/') || reference.contains('.')
}

/// The problem a path ref that names no file is: one that also holds `::` joins a path and
/// a symbol, which the agent may mean as one ref where the store wants two.
fn missing_path(id: &str, reference: &str) -> String {
    match reference.contains("::") {
        true => format!(
            "- {id}: refs {reference}, which is a path and a symbol joined; write them as two refs"
        ),
        false => format!("- {id}: refs {reference}, which does not exist"),
    }
}

/// The name a reference is searched for: its last `::` segment, since a method is rarely a literal.
fn symbol_name(reference: &str) -> &str {
    reference.rsplit("::").next().unwrap_or(reference)
}

/// The symbols of `names` that a file of `root` outside the store holds.
fn grep_symbols(root: &camino::Utf8Path, names: &[&str]) -> Result<Vec<String>, String> {
    use std::io::Write;
    let mut patterns = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
    for name in names {
        writeln!(patterns, "{name}").map_err(|e| e.to_string())?;
    }
    let patterns = camino::Utf8Path::from_path(patterns.path())
        .ok_or_else(|| "git grep: the pattern file's path is not UTF-8".to_string())?;
    let exclude = format!(":(exclude){DIR}");
    // `--untracked`: a turn that writes code and its entry in one commit would otherwise
    // find its own new symbols missing. The store's own refs name every symbol it lists, so
    // it is not searched. Exit status 1 is no match, which is no failure.
    let args = [
        "grep",
        "--untracked",
        "-F",
        "-w",
        "-o",
        "-h",
        "-f",
        patterns.as_str(),
        "--",
        ".",
        &exclude,
    ];
    let (_, stdout) = crate::git::exit_code(root, &args, &[0, 1])?;
    Ok(stdout.lines().map(|line| line.trim().to_string()).collect())
}

/// Whether `name` is one segment of a knowledge id.
fn is_segment(name: &str) -> bool {
    crate::util::fs::is_markdown_name(name) && !name.starts_with('-') && !name.ends_with('-')
}

fn joined(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

/// Whether `path` is a directory itself, not a link to one (`is_dir` would follow the link).
fn is_real_dir(path: &camino::Utf8Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

fn parent_of(id: &str) -> Option<&str> {
    id.rsplit_once('/').map(|(parent, _)| parent)
}

/// One call of the store, its arguments read: what the `knowledge` tool asks of it.
#[derive(Debug)]
pub(crate) enum Request<'a> {
    Toc {
        id: Option<&'a str>,
        page: usize,
    },
    Read(Vec<&'a str>),
    Search(&'a str),
    Check {
        page: usize,
    },
    /// A new entry named `name` under `parent`, or at the top level.
    Create {
        parent: Option<&'a str>,
        name: &'a str,
        fields: Fields<'a>,
    },
    /// The fields given of entry `id`; the others keep their value.
    Update {
        id: &'a str,
        fields: Fields<'a>,
    },
    Delete(&'a str),
    Move {
        id: &'a str,
        parent: Option<&'a str>,
    },
    Rename {
        id: &'a str,
        name: &'a str,
    },
}

impl Request<'_> {
    fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Request::Toc { .. } | Request::Read(_) | Request::Search(_) | Request::Check { .. }
        )
    }
}

/// The fields a write gives, each `None` when it is left out; an empty value is still given.
#[derive(Debug, Default)]
pub(crate) struct Fields<'a> {
    pub(crate) title: Option<&'a str>,
    pub(crate) summary: Option<&'a str>,
    pub(crate) refs: Option<Vec<&'a str>>,
    pub(crate) body: Option<&'a str>,
}

/// What a feedback turn is told when it asks for a change.
pub(crate) const READ_ONLY_REFUSAL: &str = "this is a feedback turn: the knowledge base is read-only here, and its work \
                    is discarded when the turn ends. Put what is worth recording in your \
                    closing instruction, so the turn that carries it out records it.";

/// Runs one call on the store at `root`. A failure is returned as text for the model.
pub(crate) fn run(
    root: &camino::Utf8Path,
    request: Request<'_>,
    access: Access,
) -> Result<String, String> {
    if request.is_mutation() && access == Access::Read {
        return Err(READ_ONLY_REFUSAL.to_string());
    }
    // Held from the load on: the checks of a change read the store it then writes.
    let _change = request.is_mutation().then(|| CHANGES.lock());
    let store = Store::load(root);
    match request {
        Request::Toc { id, page } => store.toc(id, page),
        Request::Read(ids) => store.read(&ids),
        Request::Search(query) => store.search(query),
        Request::Check { page } => store.check(page),
        Request::Create {
            parent,
            name,
            fields,
        } => create(&store, root, parent, name, &fields),
        Request::Update { id, fields } => update(&store, root, id, &fields),
        Request::Delete(id) => delete(&store, root, id),
        Request::Move { id, parent } => move_entry(&store, root, id, parent),
        Request::Rename { id, name } => rename(&store, root, id, name),
    }
}

/// The message every change ends with, so a turn knows its work is staged.
fn staged(paths: &[String]) -> String {
    format!(
        "Staged {}. Knowledge changes are staged by the knowledge tool so they can be \
         committed by the turn's commit. Do not unstage them.\n",
        paths.join(", ")
    )
}

/// Serializes changes to the store: two calls writing one file must not interleave.
static CHANGES: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Returns once any change in flight has finished, so a turn's close step does not race it.
pub(crate) fn settle() {
    drop(CHANGES.lock());
}

/// Records a new entry named `name` under `parent`, and stages its file.
fn create(
    store: &Store,
    root: &camino::Utf8Path,
    parent: Option<&str>,
    name: &str,
    fields: &Fields<'_>,
) -> Result<String, String> {
    let parent = holding_parent(store, parent)?;
    let name = segment_of(name)?;
    if let Some(taken) = sibling(store, parent, &name) {
        return Err(format!("{taken} already has that name; pick another"));
    }
    let entry = Entry {
        title: one_line(fields.title, "title", TITLE_MAX)?,
        summary: one_line(fields.summary, "summary", SUMMARY_MAX)?,
        refs: checked_refs(fields.refs.as_deref())?,
        body: checked_body(fields.body)?,
    };
    let id = joined(parent.unwrap_or_default(), &name);
    write_entry(root, &id, &entry)?;
    Ok(format!(
        "Recorded {id}.\n{}{}",
        staged(&[file(id.as_str())]),
        oversize_note(&entry.body)
    ))
}

/// Changes the fields `fields` gives of the entry `id`.
fn update(
    store: &Store,
    root: &camino::Utf8Path,
    id: &str,
    fields: &Fields<'_>,
) -> Result<String, String> {
    let known = store.entry(id).is_ok();
    let existing = known.then(|| store.entry(id)).transpose()?;
    let needs_both = |error: String| match known {
        true => error,
        false => {
            format!("{error} ({id} has no readable entry, so `title` and `summary` are needed)")
        }
    };
    let title = match existing {
        Some(entry) if fields.title.is_none() => entry.title.clone(),
        _ => one_line(fields.title, "title", TITLE_MAX).map_err(needs_both)?,
    };
    let summary = match existing {
        Some(entry) if fields.summary.is_none() => entry.summary.clone(),
        _ => one_line(fields.summary, "summary", SUMMARY_MAX).map_err(needs_both)?,
    };
    let entry = Entry {
        title,
        summary,
        refs: match &fields.refs {
            Some(refs) => checked_refs(Some(refs))?,
            None => existing.map(|entry| entry.refs.clone()).unwrap_or_default(),
        },
        body: match fields.body {
            Some(body) => checked_body(Some(body))?,
            None => existing.map(|entry| entry.body.clone()).unwrap_or_default(),
        },
    };
    if !store.nodes.contains_key(id) {
        return Err(format!("unknown knowledge id: {id}"));
    }
    write_entry(root, id, &entry)?;
    let done = match known {
        true => format!("Changed {id}."),
        false => format!("Rewrote {id} from scratch (it was malformed or had no entry file)."),
    };
    let note = match fields.body {
        Some(_) => oversize_note(&entry.body),
        None => String::new(),
    };
    Ok(format!("{done}\n{}{note}", staged(&[file(id)])))
}

fn delete(store: &Store, root: &camino::Utf8Path, id: &str) -> Result<String, String> {
    let id = known_id(store, id)?;
    let ids = ids_under(store, id);
    let paths = roots_of(root, id);
    stage(root, &paths, || remove_roots(root, &paths))?;
    Ok(format!("Removed {}.\n{}", ids.join(", "), staged(&paths)))
}

/// Puts the entry `id` under `parent`, or at the top level.
fn move_entry(
    store: &Store,
    root: &camino::Utf8Path,
    id: &str,
    parent: Option<&str>,
) -> Result<String, String> {
    let id = known_id(store, id)?;
    let parent = holding_parent(store, parent)?;
    if let Some(parent) = parent
        && (parent == id || parent.starts_with(&format!("{id}/")))
    {
        return Err(format!("{id} cannot go under itself"));
    }
    let name = id.rsplit('/').next().unwrap_or(id);
    if let Some(taken) = sibling(store, parent, name) {
        return Err(format!("{taken} already has that name"));
    }
    let moved = joined(parent.unwrap_or_default(), name);
    let paths = relocate(root, id, &moved)?;
    Ok(format!("Moved {id} to {moved}.\n{}", staged(&paths)))
}

/// Gives the entry `id` the name `name`, everything under it moving with it.
fn rename(store: &Store, root: &camino::Utf8Path, id: &str, name: &str) -> Result<String, String> {
    let id = known_id(store, id)?;
    let name = segment_of(name)?;
    let parent = parent_of(id);
    if let Some(taken) = sibling(store, parent, &name) {
        return Err(format!("{taken} already has that name; pick another"));
    }
    let renamed = joined(parent.unwrap_or_default(), &name);
    let paths = relocate(root, id, &renamed)?;
    Ok(format!("Renamed {id} to {renamed}.\n{}", staged(&paths)))
}

/// Moves `id` and everything under it into the id `to`, and stages both ends; returns what is staged.
fn relocate(root: &camino::Utf8Path, id: &str, to: &str) -> Result<Vec<String>, String> {
    let from = format!("{DIR}/{id}");
    let moves: Vec<(String, String)> = roots_of(root, id)
        .into_iter()
        .map(|source| {
            let rest = source.strip_prefix(&from).unwrap_or(&source);
            let target = format!("{DIR}/{to}{rest}");
            (source, target)
        })
        .collect();
    let mut staged_paths: Vec<String> = moves
        .iter()
        .flat_map(|(source, target)| [source.clone(), target.clone()])
        .collect();
    staged_paths.sort();
    stage(root, &staged_paths, || move_roots(root, &moves))?;
    Ok(staged_paths)
}

fn move_roots(root: &camino::Utf8Path, moves: &[(String, String)]) -> Result<(), String> {
    // Every target is checked before the first rename, so a refusal leaves the store as it was.
    for (_, target) in moves {
        let target = root.join(target);
        guard_links(root, &target)?;
        // A stray holding the name: renaming onto it would fail or replace it.
        if std::fs::symlink_metadata(&target).is_ok() {
            return Err(format!("{target} is already there"));
        }
    }
    for (source, target) in moves {
        let (source, target) = (root.join(source), root.join(target));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{parent}: {e}"))?;
        }
        std::fs::rename(&source, &target).map_err(|e| format!("{source}: {e}"))?;
        remove_empty_parents(root, &source);
    }
    Ok(())
}

fn roots_of(root: &camino::Utf8Path, id: &str) -> Vec<String> {
    // A link is a root too: a name in the store, removed or moved as it is, never followed.
    let mut roots = Vec::new();
    let entry_file = file(id);
    if std::fs::symlink_metadata(root.join(&entry_file)).is_ok_and(|meta| !meta.is_dir()) {
        roots.push(entry_file);
    }
    let dir = format!("{DIR}/{id}");
    if std::fs::symlink_metadata(root.join(&dir))
        .is_ok_and(|meta| meta.is_dir() || meta.is_symlink())
    {
        roots.push(dir);
    }
    roots
}

fn remove_roots(root: &camino::Utf8Path, paths: &[String]) -> Result<(), String> {
    for path in paths {
        let full = root.join(path);
        let removed = match is_real_dir(&full) {
            true => std::fs::remove_dir_all(&full),
            false => std::fs::remove_file(&full),
        };
        match removed {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("{full}: {error}")),
        }
        remove_empty_parents(root, &full);
    }
    Ok(())
}

fn remove_empty_parents(root: &camino::Utf8Path, path: &camino::Utf8Path) {
    let store = root.join(DIR);
    for dir in path
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(&store) && *dir != store)
    {
        if std::fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

/// Writes the file of `id` as `entry` lays it out, and stages it.
fn write_entry(root: &camino::Utf8Path, id: &str, entry: &Entry) -> Result<(), String> {
    let path = root.join(file(id));
    let text = entry.render()?;
    // A body the formatter lays out differently is refused, so `check` never flags what it writes.
    if entry_of(&text)?.render()? != text {
        return Err(
            "the entry does not survive the formatter; shorten or simplify its body".to_string(),
        );
    }
    let staged_path = file(id);
    stage(root, &[staged_path], || {
        // Before a directory is made: a linked store is not one to write into.
        guard_links(root, &path)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{parent}: {e}"))?;
        }
        crate::util::fs::write_atomic(&path, &text).map_err(|e| format!("{path}: {e}"))
    })
}

/// The entry a rendered file holds, in the one layout `write_entry` accepts.
fn entry_of(text: &str) -> Result<Entry, String> {
    let entry = Entry::parse(text)?;
    entry.is_written_as(text)?;
    Ok(entry)
}

/// Runs `change`, then stages `paths`; a failed staging is reported as a change left unstaged.
fn stage(
    root: &camino::Utf8Path,
    paths: &[String],
    change: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    change()?;
    match stage_paths(root, paths) {
        Ok(()) => Ok(()),
        Err(error) => Err(format!(
            "the change was made but not staged: {error}. Stage it yourself before you finish"
        )),
    }
}

fn stage_paths(root: &camino::Utf8Path, paths: &[String]) -> Result<(), String> {
    paths.iter().try_for_each(|path| stage_path(root, path))
}

/// `git add` of one path, waiting out another git process holding the index.
fn stage_path(root: &camino::Utf8Path, path: &str) -> Result<(), String> {
    // One path per call: git fails a call when one matches nothing. `:(literal)`: no globs.
    let pathspec = format!(":(literal){path}");
    for _ in 0..INDEX_LOCK_TRIES {
        match crate::git::git_output(root, &["add", "-A", "--", pathspec.as_str()]) {
            Ok(_) => return Ok(()),
            Err(error) if error.contains("index.lock") => {
                std::thread::sleep(INDEX_LOCK_WAIT);
            }
            // A path nothing holds any more is already where the index wants it.
            Err(error) if error.contains("did not match any files") => return Ok(()),
            Err(error) => return Err(error),
        }
    }
    Err("git could not take its index: another git process is holding index.lock".to_string())
}

/// The store's file for `id`, relative to the repository root.
fn file(id: &str) -> String {
    format!("{DIR}/{id}.md")
}

/// Refuses a file that would be written through a link, or into one.
fn guard_links(root: &camino::Utf8Path, path: &camino::Utf8Path) -> Result<(), String> {
    for dir in [&root.join("docs"), &root.join(DIR)] {
        if std::fs::symlink_metadata(dir).is_ok_and(|meta| !meta.is_dir()) {
            return Err(format!("{dir} is not a directory of its own"));
        }
    }
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
        return Err(format!("{path} is a link, not an entry file"));
    }
    let store = root.join(DIR);
    for dir in path
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(&store))
    {
        if std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_symlink()) {
            return Err(format!("{dir} is a link, not a directory of the store"));
        }
    }
    Ok(())
}

/// A parent, which must be an entry that holds children.
fn holding_parent<'a>(store: &Store, parent: Option<&'a str>) -> Result<Option<&'a str>, String> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    if !store.nodes.contains_key(parent) {
        return Err(format!("unknown knowledge id: {parent}"));
    }
    store
        .entry(parent)
        .map_err(|error| format!("{parent} cannot hold entries: {error}"))?;
    Ok(Some(parent))
}

/// `id`, which must be an id of the store.
fn known_id<'a>(store: &Store, id: &'a str) -> Result<&'a str, String> {
    match store.nodes.contains_key(id) {
        true => Ok(id),
        false => Err(format!("unknown knowledge id: {id}")),
    }
}

/// A `name`, normalized into one segment of an id.
fn segment_of(raw: &str) -> Result<String, String> {
    let name: String = raw
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let name: String = name
        .split('-')
        .filter(|part| !part.is_empty())
        .collect::<Vec<&str>>()
        .join("-");
    if name.is_empty() {
        return Err("`name` has no letters or digits to make a name of".to_string());
    }
    if name.len() > NAME_MAX {
        return Err(format!("`name` is longer than {NAME_MAX} characters"));
    }
    Ok(name)
}

/// A one-line `title` or `summary`, which must be given.
fn one_line(value: Option<&str>, key: &str, limit: usize) -> Result<String, String> {
    let value = value
        .ok_or_else(|| format!("missing string argument `{key}`"))?
        .trim();
    if value.is_empty() {
        return Err(format!("`{key}` is empty"));
    }
    if value.lines().count() > 1 {
        return Err(format!("`{key}` holds more than one line"));
    }
    if value.chars().count() > limit {
        return Err(format!("`{key}` is longer than {limit} characters"));
    }
    Ok(value.to_string())
}

fn checked_body(body: Option<&str>) -> Result<String, String> {
    let body = body.unwrap_or_default().trim();
    if body.chars().count() > BODY_MAX {
        return Err(format!(
            "`body` is longer than {BODY_MAX} characters; split the topic into child entries (`write` with `parent`)"
        ));
    }
    Ok(body.to_string())
}

fn oversize_note(body: &str) -> String {
    let length = body.chars().count();
    match length > BODY_HINT {
        true => format!(
            "\nThe body is {length} characters; entries read best around {BODY_TARGET}. If it covers two topics a child entry (`write` with `parent`) may help; fine to leave as it is."
        ),
        false => String::new(),
    }
}

fn checked_refs(refs: Option<&[&str]>) -> Result<Vec<String>, String> {
    refs.unwrap_or_default()
        .iter()
        .map(|reference| {
            let text = reference.trim();
            if text.is_empty() {
                return Err("`refs` holds an empty reference".to_string());
            }
            if text.contains(',') || text.contains('\n') {
                return Err(format!(
                    "`refs` holds `{text}`, which has a comma or a line break"
                ));
            }
            Ok(text.to_string())
        })
        .collect()
}

/// The id of `parent`'s child named `name`, if one is taken.
fn sibling(store: &Store, parent: Option<&str>, name: &str) -> Option<String> {
    let id = joined(parent.unwrap_or_default(), name);
    store.nodes.contains_key(&id).then_some(id)
}

/// `id` and every id under it, in id order.
fn ids_under(store: &Store, id: &str) -> Vec<String> {
    let below = format!("{id}/");
    store
        .nodes
        .keys()
        .filter(|node| node.as_str() == id || node.starts_with(&below))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::test_support::{entry, read_back, rendered, staged_repo, store_of};
    use crate::util::test_support::temp_root;

    #[test]
    fn a_directory_never_replaces_its_entry_file() {
        let file = || Node::File {
            text: String::new(),
            entry: Ok(entry("t", "s")),
        };
        let (_tmp, root) = temp_root();
        let mut file_first = Store {
            root: root.clone(),
            nodes: BTreeMap::new(),
            strays: Vec::new(),
        };
        file_first.nodes.insert("a".to_string(), file());
        file_first.insert_dir("a");
        assert!(matches!(file_first.nodes["a"], Node::File { .. }));

        let mut dir_first = Store {
            root,
            nodes: BTreeMap::new(),
            strays: Vec::new(),
        };
        dir_first.insert_dir("a");
        dir_first.nodes.insert("a".to_string(), file());
        assert!(matches!(dir_first.nodes["a"], Node::File { .. }));
    }

    #[test]
    fn an_entry_round_trips_through_its_file() {
        let mut written = entry("Closing a turn", "What a turn does when it ends.");
        written.refs = vec![
            "src/agent/turn/close.rs".to_string(),
            "discard_turn_work".to_string(),
        ];
        written.body = "A turn that works in the repository ends with a reset.".to_string();
        let text = written.render().unwrap();
        assert!(text.starts_with("---\ntitle: Closing a turn\nsummary: What a turn does when it ends.\nrefs: src/agent/turn/close.rs, discard_turn_work\n---\n\n"));
        assert!(text.ends_with("reset.\n"));
        let read = read_back(&text).unwrap();
        assert_eq!(read.title, written.title);
        assert_eq!(read.refs, written.refs);
        assert_eq!(read.body, written.body);
        assert_eq!(read.render().unwrap(), text);
    }

    #[test]
    fn an_entry_without_a_body_or_refs_round_trips() {
        let text = entry("A title", "A summary.").render().unwrap();
        assert_eq!(text, "---\ntitle: A title\nsummary: A summary.\n---\n");
        assert!(read_back(&text).unwrap().body.is_empty());
    }

    #[test]
    fn a_body_holding_a_rule_line_is_kept() {
        let mut written = entry("Rules", "A rule in the body.");
        written.body = "Above\n\n---\n\nBelow".to_string();
        let text = written.render().unwrap();
        assert_eq!(read_back(&text).unwrap().body, written.body);
    }

    #[test]
    fn a_file_without_its_metadata_block_is_refused() {
        let error = read_back("Just a body.\n").unwrap_err();
        assert!(error.contains("no metadata block"), "{error}");
        let missing = read_back("---\nsummary: s\n---\n").unwrap_err();
        assert_eq!(missing, "it has no title");
        let missing = read_back("---\ntitle: t\n---\n").unwrap_err();
        assert_eq!(missing, "it has no summary");
    }

    #[test]
    fn an_entry_is_read_by_its_metadata_whatever_its_layout() {
        let mut written = entry("Bullets", "A list.");
        written.body = "* one".to_string();
        let mut text = written.render().unwrap();
        assert!(text.ends_with("- one\n"), "{text}");
        text = text.replace("- one", "* one");
        let read = Entry::parse(&text).unwrap();
        assert_eq!(read.body, "* one");
        assert!(read.is_written_as(&text).is_err());
    }

    #[test]
    fn a_file_saved_without_its_last_newline_is_still_the_entry_it_holds() {
        let text = entry("A title", "A summary.").render().unwrap();
        assert!(read_back(text.trim_end()).is_ok());
    }

    #[test]
    fn the_store_reads_the_tree_of_entries_and_their_children() {
        let first = entry("First", "The first entry.");
        let second = entry("Second", "A child of the first.");
        let (_tmp, root) = store_of(&rendered(&[("first", first), ("first/second", second)]));
        let store = Store::load(&root);
        assert_eq!(store.children(None), ["first"]);
        assert_eq!(store.children(Some("first")), ["first/second"]);
        assert_eq!(
            store.describe("first"),
            "first: First — The first entry. (1 child)"
        );
        assert_eq!(store.entries().count(), 2);
    }

    #[test]
    fn the_store_skips_names_that_are_not_ids_and_never_follows_a_link() {
        let (_tmp, root) = store_of(&rendered(&[("good", entry("Good", "Kept."))]));
        let dir = root.join(DIR);
        std::fs::write(
            dir.join("Bad_Name.md"),
            entry("Bad", "Skipped.").render().unwrap(),
        )
        .unwrap();
        std::fs::write(dir.join("notes.txt"), "not an entry").unwrap();
        std::fs::create_dir_all(dir.join("Upper")).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("x.md"),
            entry("Out", "Outside.").render().unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("linked")).unwrap();

        let store = Store::load(&root);
        assert_eq!(store.nodes.keys().collect::<Vec<_>>(), ["good"]);
        assert_eq!(
            store
                .strays
                .iter()
                .map(|stray| stray.to_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "docs/knowledge/Bad_Name.md",
                "docs/knowledge/Upper",
                "docs/knowledge/linked",
                "docs/knowledge/notes.txt"
            ]
        );
    }

    #[test]
    fn a_store_reached_through_a_link_is_not_read() {
        // An entry that exists only outside the repository's `docs/`, under `elsewhere/`.
        let (_tmp, root) = temp_root();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("knowledge")).unwrap();
        let text = entry("Outside", "Not in the store.").render().unwrap();
        std::fs::write(elsewhere.join("knowledge/out.md"), text).unwrap();

        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("knowledge"), root.join(DIR)).unwrap();
        assert_eq!(Store::load(&root).entries().count(), 0);

        std::fs::remove_file(root.join(DIR)).unwrap();
        std::fs::remove_dir(root.join("docs")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("docs")).unwrap();
        assert_eq!(Store::load(&root).entries().count(), 0);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_malformed_rather_than_read() {
        let (_tmp, root) = store_of(&rendered(&[("good", entry("Good", "Kept."))]));
        std::fs::write(root.join(DIR).join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
        let store = Store::load(&root);
        let page = store.toc(None, 1).unwrap();
        assert!(
            page.contains("- binary: (malformed: it cannot be read:"),
            "{page}"
        );
        assert!(page.contains("- good: Good — Kept."), "{page}");
        assert_eq!(store.entries().count(), 1);
    }

    #[test]
    fn a_directory_without_an_entry_file_is_malformed_but_its_children_are_reachable() {
        let (_tmp, root) = store_of(&rendered(&[("x/y", entry("A child", "Under a bare dir."))]));
        let store = Store::load(&root);
        assert_eq!(
            store.describe("x"),
            "x: (malformed: it has no entry file) (1 child)"
        );
        let page = store.toc(Some("x"), 1).unwrap();
        assert!(
            page.contains("x: (malformed: it has no entry file)"),
            "{page}"
        );
        assert!(
            page.contains("- x/y: A child — Under a bare dir."),
            "{page}"
        );
    }

    #[test]
    fn toc_lists_the_top_level_and_names_the_next_page() {
        let entries: Vec<(String, Entry)> = (0..35)
            .map(|i| {
                (
                    format!("e{i:02}"),
                    entry(&format!("Entry {i}"), "A summary."),
                )
            })
            .collect();
        let files: Vec<(&str, String)> = entries
            .iter()
            .map(|(id, entry)| (id.as_str(), entry.render().unwrap()))
            .collect();
        let (_tmp, root) = store_of(&files);
        let store = Store::load(&root);
        let first = store.toc(None, 1).unwrap();
        assert!(
            first.starts_with("Knowledge base: 35 entries at the top level (page 1 of 2)."),
            "{first}"
        );
        assert!(first.contains("- e00: Entry 0 — A summary."));
        assert!(!first.contains("- e30:"));
        assert!(first.ends_with("More entries: toc page=2\n"));
        let second = store.toc(None, 2).unwrap();
        assert!(second.contains("- e30: Entry 30 — A summary."));
        assert!(!second.contains("More entries"));
    }

    #[test]
    fn an_empty_or_missing_store_says_so() {
        let (tmp, root) = temp_root();
        let empty = Store::load(&root);
        assert_eq!(empty.toc(None, 1).unwrap(), "No knowledge recorded yet.\n");
        std::fs::create_dir_all(root.join(DIR)).unwrap();
        assert_eq!(
            Store::load(&root).toc(None, 1).unwrap(),
            "No knowledge recorded yet.\n"
        );
        drop(tmp);
    }

    #[test]
    fn toc_of_an_unknown_id_is_an_error() {
        let (_tmp, root) = store_of(&rendered(&[("a", entry("A", "An entry."))]));
        let error = Store::load(&root).toc(Some("nope"), 1).unwrap_err();
        assert_eq!(error, "unknown knowledge id: nope");
    }

    #[test]
    fn toc_of_an_entry_without_children_says_so() {
        let (_tmp, root) = store_of(&rendered(&[("a", entry("A", "An entry."))]));
        let page = Store::load(&root).toc(Some("a"), 1).unwrap();
        assert_eq!(page, "a: A — An entry.\n\nNo children.\n");
    }

    #[test]
    fn read_returns_entries_and_reports_the_ids_it_cannot() {
        let mut written = entry("A", "An entry.");
        written.refs = vec!["src/x.rs".to_string()];
        written.body = "Reads work.".to_string();
        let child = entry("B", "A child.");
        let (_tmp, root) = store_of(&rendered(&[("a", written), ("a/b", child)]));
        let store = Store::load(&root);
        let text = store.read(&["a", "nope"]).unwrap();
        assert!(text.starts_with("# a: A\n\nAn entry.\n"), "{text}");
        assert!(text.contains("\nrefs: src/x.rs\n"));
        assert!(text.contains("\nReads work.\n"));
        assert!(text.contains("\nChildren: a/b\n"));
        assert!(text.ends_with("# nope\n\n(no such entry)\n"));
        assert_eq!(store.read(&[]).unwrap_err(), "name at least one id");
        let many = vec!["a"; READ_MAX_IDS + 1];
        assert!(store.read(&many).is_err());
    }

    #[test]
    fn search_finds_an_entry_by_title_and_by_a_body_word_without_repeating_it() {
        let mut turn = entry("Closing a turn", "How a turn ends.");
        turn.body = "A turn ends with a hard reset of the tree.".to_string();
        let other = entry("Reftlink copies", "A copy of the repository.");
        let (_tmp, root) = store_of(&rendered(&[("turn", turn), ("copies", other)]));
        let store = Store::load(&root);

        let by_title = store.search("turn").unwrap();
        assert!(by_title.contains("- turn: Closing a turn — How a turn ends."));
        assert!(!by_title.contains("copies:"));

        let by_body = store.search("hard reset").unwrap();
        assert!(by_body.starts_with("hard reset: 1 entry\n"), "{by_body}");
        assert!(by_body.contains("- turn:"));

        // A fuzzy hit is not listed again for its body; a body match needs every word.
        let both = store.search("turn reset").unwrap();
        assert_eq!(both.matches("- turn:").count(), 1, "{both}");
        assert!(both.starts_with("turn reset: 1 entry\n"), "{both}");
        let title = store.search("turn").unwrap();
        assert_eq!(title.matches("- turn:").count(), 1, "{title}");
        assert_eq!(
            store.search("nothing").unwrap(),
            "Nothing in the knowledge base matches \"nothing\".\n"
        );
        assert_eq!(store.search("  ").unwrap_err(), "the query is empty");
    }

    #[test]
    fn search_says_when_the_page_of_matches_was_cut() {
        let entries: Vec<(String, Entry)> = (0..25)
            .map(|i| {
                (
                    format!("e{i:02}"),
                    entry(&format!("Entry {i}"), "A summary."),
                )
            })
            .collect();
        let files: Vec<(&str, String)> = entries
            .iter()
            .map(|(id, entry)| (id.as_str(), entry.render().unwrap()))
            .collect();
        let (_tmp, root) = store_of(&files);
        let store = Store::load(&root);

        let cut = store.search("summary").unwrap();
        assert!(
            cut.starts_with(&format!("summary: {SEARCH_MAX_HITS} entries\n")),
            "{cut}"
        );
        assert!(
            cut.ends_with(&format!(
                "\nAt least {SEARCH_MAX_HITS} matches: narrow the query to see the rest.\n"
            )),
            "{cut}"
        );

        // A page that came out short names nothing more.
        let (_tmp, root) = store_of(&rendered(&[("a", entry("A", "An entry."))]));
        let short = Store::load(&root).search("a").unwrap();
        assert!(!short.contains("narrow the query"), "{short}");
    }

    #[test]
    fn segments_are_lowercase_words_of_letters_digits_and_dashes() {
        for good in ["a", "a-b", "turn-closing", "a1"] {
            assert!(is_segment(good), "{good}");
        }
        for bad in ["", "-a", "a-", "A", "a_b", "a.b", "a b", ".."] {
            assert!(!is_segment(bad), "{bad}");
        }
    }

    #[test]
    fn ids_nest_and_names_their_parent() {
        assert_eq!(parent_of("a"), None);
        assert_eq!(parent_of("a/b"), Some("a"));
        assert_eq!(parent_of("a/b/c"), Some("a/b"));
        assert_eq!(joined("", "a"), "a");
        assert_eq!(joined("a", "b"), "a/b");
    }

    #[test]
    fn a_name_becomes_one_segment_of_an_id() {
        let named = segment_of;
        assert_eq!(named("Closing a turn").unwrap(), "closing-a-turn");
        assert_eq!(named("  Twin::Peaks  ").unwrap(), "twin-peaks");
        assert_eq!(named("a--b").unwrap(), "a-b");
        assert_eq!(named("__x__").unwrap(), "x");
        assert_eq!(
            named("  !!!  ").unwrap_err(),
            "`name` has no letters or digits to make a name of"
        );
        let long = "a".repeat(NAME_MAX + 1);
        assert!(named(&long).unwrap_err().contains("longer than 32"));
    }

    #[test]
    fn a_title_and_a_summary_are_one_line_within_their_limit() {
        let line = |value: &str, limit: usize| one_line(Some(value), "title", limit);
        assert_eq!(
            one_line(None, "title", TITLE_MAX).unwrap_err(),
            "missing string argument `title`"
        );
        assert_eq!(line("A title", TITLE_MAX).unwrap(), "A title");
        assert_eq!(line("  A title  ", TITLE_MAX).unwrap(), "A title");
        assert_eq!(line("", TITLE_MAX).unwrap_err(), "`title` is empty");
        assert_eq!(
            line("one\ntwo", TITLE_MAX).unwrap_err(),
            "`title` holds more than one line"
        );
        let long = "x".repeat(TITLE_MAX + 1);
        assert_eq!(
            line(&long, TITLE_MAX).unwrap_err(),
            "`title` is longer than 60 characters"
        );
    }

    #[test]
    fn a_reference_holds_no_comma_and_no_line_break() {
        let refs = |value: &[&str]| checked_refs(Some(value));
        assert_eq!(
            refs(&[" src/a.rs ", "Recorder"]).unwrap(),
            ["src/a.rs", "Recorder"]
        );
        assert!(refs(&["a,b"]).unwrap_err().contains("comma"));
        assert!(refs(&["a\nb"]).unwrap_err().contains("comma"));
        assert!(refs(&[""]).unwrap_err().contains("empty"));
        assert!(checked_refs(None).unwrap().is_empty());
    }

    #[test]
    fn settle_waits_for_a_change_in_flight() {
        let held = CHANGES.lock();
        let (sender, receiver) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            settle();
            sender.send(()).unwrap();
        });
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        drop(held);
        receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        waiter.join().unwrap();
    }

    #[test]
    fn staging_a_name_with_glob_characters_stages_that_file_only() {
        let (_tmp, root) = staged_repo(&[]);
        std::fs::write(root.join(DIR).join("a1.md"), "").unwrap();
        std::fs::write(root.join(DIR).join("a[1].md"), "").unwrap();
        stage_path(&root, "docs/knowledge/a[1].md").unwrap();
        assert_eq!(
            crate::util::test_support::git(&root, &["diff", "--cached", "--name-only"]),
            "docs/knowledge/a[1].md"
        );
    }

    #[test]
    fn a_symbol_ref_is_looked_up_by_its_last_segment() {
        assert_eq!(symbol_name("Store::entry"), "entry");
        assert_eq!(symbol_name("RefKind::Branch"), "Branch");
        assert_eq!(symbol_name("grep"), "grep");
        assert!(is_path("src/agent/tools.rs"));
        assert!(is_path("Cargo.toml"));
        assert!(!is_path("ToolContext"));
        assert!(!is_path("Store::entry"));
    }
}
