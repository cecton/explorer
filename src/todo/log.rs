//! The log of a todo item: one `log/<seq>.md` file per entry, so editing or deleting a
//! comment is a single-file write. A file is a `key: value` header, a `---` line, then
//! the text.

pub(crate) const LOG_DIR: &str = "log";
const SEPARATOR: &str = "---";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    /// Written by a person or an agent; the user may edit and delete it.
    Comment,
    /// Written by the store about a change it made; nobody edits or deletes it.
    Event,
}

impl EntryKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Event => "event",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "comment" => Some(Self::Comment),
            "event" => Some(Self::Event),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub seq: u32,
    pub kind: EntryKind,
    pub author: crate::todo::Actor,
    /// The conversation node the entry came from; absent when none was involved.
    pub node: Option<String>,
    pub created: String,
    pub edited: Option<String>,
    pub text: String,
}

impl Entry {
    fn to_text(&self) -> String {
        let mut out = format!(
            "kind: {}\nauthor: {}\ncreated: {}\n",
            self.kind.as_str(),
            self.author.as_str(),
            self.created
        );
        if let Some(node) = &self.node {
            out.push_str(&format!("node: {node}\n"));
        }
        if let Some(edited) = &self.edited {
            out.push_str(&format!("edited: {edited}\n"));
        }
        out.push_str(SEPARATOR);
        out.push('\n');
        out.push_str(&self.text);
        out
    }

    fn parse(seq: u32, text: &str) -> Option<Self> {
        use crate::todo::Actor;
        let (header, body) = text.split_once(&format!("\n{SEPARATOR}\n"))?;
        let mut entry = Self {
            seq,
            kind: EntryKind::Event,
            author: Actor::Agent,
            node: None,
            created: String::new(),
            edited: None,
            text: body.to_string(),
        };
        for (key, value) in crate::util::text::key_values(header) {
            match key {
                "kind" => entry.kind = EntryKind::parse(value)?,
                "author" => entry.author = Actor::parse(value)?,
                "node" => entry.node = Some(value.to_string()),
                "created" => entry.created = value.to_string(),
                "edited" => entry.edited = Some(value.to_string()),
                _ => {}
            }
        }
        Some(entry)
    }
}

fn entry_path(item_dir: &camino::Utf8Path, seq: u32) -> camino::Utf8PathBuf {
    item_dir.join(LOG_DIR).join(format!("{seq:04}.md"))
}

fn seqs(item_dir: &camino::Utf8Path) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir(item_dir.join(LOG_DIR)) else {
        return Vec::new();
    };
    let mut seqs: Vec<u32> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.strip_suffix(".md")?.parse().ok()
        })
        .collect();
    seqs.sort_unstable();
    seqs
}

/// Every entry of the item, oldest first; one that cannot be read is skipped.
pub(crate) fn read_all(item_dir: &camino::Utf8Path) -> Vec<Entry> {
    seqs(item_dir)
        .into_iter()
        .filter_map(|seq| read_one(item_dir, seq))
        .collect()
}

pub(crate) fn read_one(item_dir: &camino::Utf8Path, seq: u32) -> Option<Entry> {
    let text = std::fs::read_to_string(entry_path(item_dir, seq)).ok()?;
    Entry::parse(seq, &text)
}

/// The number for a new entry: past the highest on disk and past `floor`, the highest
/// ever handed out, so a deleted entry's number is not given to another.
pub(crate) fn next_seq(item_dir: &camino::Utf8Path, floor: u32) -> u32 {
    seqs(item_dir)
        .last()
        .map_or(floor, |last| (*last).max(floor))
        + 1
}

/// Writes the entry at its own number, replacing what is there.
pub(crate) fn append(item_dir: &camino::Utf8Path, entry: &Entry) -> std::io::Result<()> {
    std::fs::create_dir_all(item_dir.join(LOG_DIR))?;
    crate::util::fs::write_atomic(&entry_path(item_dir, entry.seq), &entry.to_text())
}

pub(crate) fn remove(item_dir: &camino::Utf8Path, seq: u32) -> std::io::Result<()> {
    std::fs::remove_file(entry_path(item_dir, seq))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Actor;

    fn comment(text: &str) -> Entry {
        Entry {
            seq: 0,
            kind: EntryKind::Comment,
            author: Actor::Agent,
            node: Some("2026-10-05T14-32-07Z".to_string()),
            created: "2026-12-01T10:00:00Z".to_string(),
            edited: None,
            text: text.to_string(),
        }
    }

    #[test]
    fn an_entry_round_trips_with_a_text_that_holds_the_separator() {
        let text = "first\n---\nsecond: still text\n\n";
        let mut entry = comment(text);
        entry.edited = Some("2026-12-01T11:00:00Z".to_string());
        entry.seq = 3;
        assert_eq!(Entry::parse(3, &entry.to_text()), Some(entry));
    }

    #[test]
    fn an_entry_with_an_empty_text_round_trips() {
        let mut entry = comment("");
        entry.seq = 1;
        assert_eq!(Entry::parse(1, &entry.to_text()), Some(entry));
    }

    #[test]
    fn next_seq_skips_the_numbers_of_deleted_entries() {
        let (_tmp, dir) = crate::util::test_support::temp_root();
        assert_eq!(next_seq(&dir, 0), 1);
        append(
            &dir,
            &Entry {
                seq: 1,
                ..comment("a")
            },
        )
        .unwrap();
        append(
            &dir,
            &Entry {
                seq: 2,
                ..comment("b")
            },
        )
        .unwrap();
        remove(&dir, 2).unwrap();
        assert_eq!(next_seq(&dir, 2), 3);
        assert_eq!(next_seq(&dir, 0), 2);
        let texts: Vec<String> = read_all(&dir).into_iter().map(|e| e.text).collect();
        assert_eq!(texts, ["a"]);
    }

    #[test]
    fn a_header_without_kind_or_author_reads_as_an_agents_event() {
        let entry = Entry::parse(1, "created: x\n---\nhi").unwrap();
        assert_eq!(entry.kind, EntryKind::Event);
        assert_eq!(entry.author, Actor::Agent);
    }
}
