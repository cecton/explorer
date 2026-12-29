//! The `knowledge` tool: the JSON an agent calls the knowledge base with, read into a
//! `knowledge::Request`. The store and its rules are `crate::knowledge`'s, not this file's.

/// Whether one call of the tool changes the store rather than reading it.
pub(crate) fn is_mutation(args: &serde_json::Value) -> bool {
    matches!(
        args.get("action").and_then(serde_json::Value::as_str),
        Some("write" | "delete" | "move" | "rename")
    )
}

/// The description and schema of the tool for `access`, offering only what it may do.
pub(crate) struct Spec {
    pub(crate) description: String,
    pub(crate) schema: serde_json::Value,
}

pub(crate) fn spec(access: crate::knowledge::Access) -> Spec {
    use crate::knowledge::Access;
    let mut actions = vec!["toc", "read", "search", "check"];
    let mut description = "Consult the knowledge base of this repository: short entries, \
                           under docs/knowledge/, about how its code works. `toc` lists \
                           entries, or with `id` one entry and its children; `read` \
                           returns the given entries; `search` finds entries by title, \
                           summary and body; `check` lists what is wrong with the base: \
                           entries that cannot be read, entries not laid out as Explorer \
                           writes them, entries without `refs` or whose `refs` name no code, \
                           directories that hold children but no entry of their own, \
                           and files or directories the store holds no id for."
        .to_string();
    if access == Access::Write {
        actions.extend(["write", "delete", "move", "rename"]);
        description.push_str(
            " `write` records an entry (without an `id`) or changes the fields it is given \
             (with one); `delete` removes an entry and everything under it; `move` puts an \
             entry under another one; `rename` gives it another name. Each change is staged, \
             so the turn's commit takes it.",
        );
    }
    let id_for = match access {
        Access::Read => "`toc`",
        Access::Write => "`toc`, `write`, `delete`, `move` and `rename`",
    };
    let mut properties = serde_json::json!({
        "action": {"type": "string", "enum": actions},
        "id": {"type": "string", "description": format!("Knowledge id: the entry, for {id_for}")},
        "page": {"type": "integer", "description": "Page of the list, for `toc` and `check`"},
        "ids": {"type": "array", "items": {"type": "string"}, "description": "Knowledge ids, for `read`"},
        "query": {"type": "string", "description": "Words to look for, for `search`"}
    });
    if access == Access::Write {
        let properties = properties.as_object_mut().expect("an object");
        for (key, value) in [
            (
                "parent",
                serde_json::json!({
                    "type": "string",
                    "description": "Id of the entry the entry goes under, for `write` and `move`; the top level when absent"
                }),
            ),
            (
                "name",
                serde_json::json!({
                    "type": "string",
                    "description": "Name of the entry's id, for `write` without an `id` and for `rename`: lowercase letters, digits and dashes, at most 32 characters"
                }),
            ),
            (
                "title",
                serde_json::json!({"type": "string", "description": "One line, at most 60 characters"}),
            ),
            (
                "summary",
                serde_json::json!({
                    "type": "string",
                    "description": "One line, at most 200 characters, saying what the entry is about"
                }),
            ),
            (
                "refs",
                serde_json::json!({
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "The code the entry describes: a path from the repository root or a bare symbol name, one per item, with no comma or line break"
                }),
            ),
            (
                "body",
                serde_json::json!({
                    "type": "string",
                    "description": "Markdown, aim for about 2000 characters (hard maximum 5000); split a longer topic into child entries; it is stored as Explorer's formatter lays it out"
                }),
            ),
        ] {
            properties.insert(key.to_string(), value);
        }
    }
    Spec {
        description,
        schema: serde_json::json!({
            "type": "object",
            "properties": properties,
            "required": ["action"]
        }),
    }
}

/// Runs one call of the `knowledge` tool. A failure is returned as text for the model.
pub(crate) fn run(
    root: &camino::Utf8Path,
    args: &serde_json::Value,
    access: crate::knowledge::Access,
) -> Result<String, String> {
    use crate::knowledge::Access;
    // Before any argument is read: a feedback turn gets the refusal whatever the call holds.
    if is_mutation(args) && access == Access::Read {
        return Err(crate::knowledge::READ_ONLY_REFUSAL.to_string());
    }
    crate::knowledge::run(root, crate::agent::knowledge_tool::request(args)?, access)
}

fn request(args: &serde_json::Value) -> Result<crate::knowledge::Request<'_>, String> {
    use crate::knowledge::Request;
    let page = || crate::agent::tools::usize_arg(args, "page").unwrap_or(1);
    Ok(match crate::agent::tools::str_arg(args, "action")? {
        "toc" => Request::Toc {
            id: args.get("id").and_then(serde_json::Value::as_str),
            page: page(),
        },
        "read" => Request::Read(crate::agent::knowledge_tool::ids(args)?),
        "search" => Request::Search(crate::agent::tools::str_arg(args, "query")?),
        "check" => Request::Check { page: page() },
        "write" if has(args, "id") => {
            if has(args, "name") {
                return Err(
                    "`rename` gives an entry another name; `write` changes its text".to_string(),
                );
            }
            if has(args, "parent") {
                return Err(
                    "`move` puts an entry under another one; `write` changes its text".to_string(),
                );
            }
            Request::Update {
                id: crate::agent::tools::str_arg(args, "id")?,
                fields: crate::agent::knowledge_tool::fields(args)?,
            }
        }
        "write" => Request::Create {
            parent: crate::agent::knowledge_tool::parent(args)?,
            name: crate::agent::tools::str_arg(args, "name")?,
            fields: crate::agent::knowledge_tool::fields(args)?,
        },
        "delete" => Request::Delete(crate::agent::tools::str_arg(args, "id")?),
        "move" => Request::Move {
            id: crate::agent::tools::str_arg(args, "id")?,
            parent: crate::agent::knowledge_tool::parent(args)?,
        },
        "rename" => Request::Rename {
            id: crate::agent::tools::str_arg(args, "id")?,
            name: crate::agent::tools::str_arg(args, "name")?,
        },
        other => return Err(format!("unknown action: {other}")),
    })
}

/// The value `args` gives `key`; a JSON null is no value, so it gives none.
fn given<'a>(args: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    args.get(key).filter(|value| !value.is_null())
}

/// Whether `args` was given `key`, which an empty value still does and a null does not.
fn has(args: &serde_json::Value, key: &str) -> bool {
    given(args, key).is_some()
}

/// The string `args` gives `key`, if it gives one.
fn given_str<'a>(args: &'a serde_json::Value, key: &str) -> Result<Option<&'a str>, String> {
    given(args, key)
        .map(|value| {
            value
                .as_str()
                .ok_or_else(|| format!("`{key}` is not a string"))
        })
        .transpose()
}

fn parent(args: &serde_json::Value) -> Result<Option<&str>, String> {
    given_str(args, "parent")
}

fn fields(args: &serde_json::Value) -> Result<crate::knowledge::Fields<'_>, String> {
    let refs = given(args, "refs")
        .map(|refs| {
            refs.as_array()
                .ok_or("`refs` is not a list")?
                .iter()
                .map(|reference| {
                    reference
                        .as_str()
                        .ok_or_else(|| "`refs` holds a non-string".to_string())
                })
                .collect::<Result<Vec<&str>, String>>()
        })
        .transpose()?;
    Ok(crate::knowledge::Fields {
        title: given_str(args, "title")?,
        summary: given_str(args, "summary")?,
        refs,
        body: given_str(args, "body")?,
    })
}

fn ids(args: &serde_json::Value) -> Result<Vec<&str>, String> {
    let ids = args
        .get("ids")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "missing array argument `ids`".to_string())?;
    ids.iter()
        .map(|id| {
            id.as_str()
                .ok_or_else(|| "`ids` holds a non-string".to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::test_support::{
        checked_repo, entry, entry_with_strays, rendered, staged, staged_repo, store_of,
    };
    use crate::knowledge::{Access, DIR, Store};
    use crate::util::test_support::temp_root;

    /// One call, as a commit turn makes it.
    fn run(root: &camino::Utf8Path, args: &serde_json::Value) -> Result<String, String> {
        crate::agent::knowledge_tool::run(root, args, Access::Write)
    }

    fn record(id: &str, name: &str, title: &str, summary: &str) -> serde_json::Value {
        let mut args = serde_json::json!({
            "action": "write",
            "name": name,
            "title": title,
            "summary": summary,
        });
        if id.is_empty() {
            return args;
        }
        args["id"] = serde_json::json!(id);
        args
    }

    #[test]
    fn check_names_what_the_store_holds_no_id_for() {
        let (_tmp, root) = checked_repo();
        let dir = root.join(DIR);
        std::fs::write(dir.join("Upper.md"), "").unwrap();
        std::fs::write(dir.join("stray.txt"), "").unwrap();
        std::fs::write(dir.join("good.md.orig"), "").unwrap();
        std::fs::create_dir_all(dir.join("Bad_Dir")).unwrap();
        std::fs::write(dir.join("Bad_Dir/y.md"), "").unwrap();
        std::fs::create_dir_all(root.join("outside")).unwrap();
        std::os::unix::fs::symlink(root.join("outside"), dir.join("link.md")).unwrap();

        let reported = check(&root);
        assert!(
            !reported.contains("Bad_Dir/y.md"),
            "one line per directory\n{reported}"
        );
        for stray in [
            "docs/knowledge/Upper.md",
            "docs/knowledge/stray.txt",
            "docs/knowledge/good.md.orig",
            "docs/knowledge/Bad_Dir",
            "docs/knowledge/link.md",
        ] {
            assert!(
                reported.contains(&format!("- {stray}: nothing of the store holds this")),
                "{stray}\n{reported}"
            );
        }
        // The entry that is in the store is not named.
        assert!(
            !reported.contains("- docs/knowledge/good.md:"),
            "{reported}"
        );
    }

    #[test]
    fn a_file_name_that_is_not_utf8_is_a_stray_the_check_names() {
        use std::os::unix::ffi::OsStringExt;
        let (_tmp, root) = checked_repo();
        let name = std::ffi::OsString::from_vec(b"bad-\xff.md".to_vec());
        std::fs::write(root.join(DIR).as_std_path().join(name), "").unwrap();

        let reported = check(&root);
        assert!(
            reported.contains(r#"- "docs/knowledge/bad-\xFF.md": nothing of the store holds this"#),
            "{reported}"
        );
    }

    /// Root reads every directory, so there is nothing unreadable to find, as in `src/scan.rs`.
    #[test]
    fn a_directory_that_cannot_be_read_is_one_stray_and_an_unreadable_root_is_none() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let mode = |path: &camino::Utf8Path, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        let (_tmp, root) = checked_repo();
        let dir = root.join(DIR);
        std::fs::create_dir_all(dir.join("locked")).unwrap();
        mode(&dir.join("locked"), 0o000);
        let reported = check(&root);
        mode(&dir.join("locked"), 0o755);
        // One record for the path: the stray, not also a bare directory with no entry file.
        assert!(
            reported.contains("- docs/knowledge/locked: nothing of the store holds this"),
            "{reported}"
        );
        assert!(!reported.contains("- locked:"), "{reported}");

        mode(&dir, 0o000);
        let unreadable = check(&root);
        mode(&dir, 0o755);
        // A store root that cannot be read is empty, not a stray telling the agent to remove it.
        assert_eq!(unreadable, "No knowledge recorded yet.\n");
    }

    #[test]
    fn check_does_not_flag_a_long_body() {
        let (_tmp, root) = checked_repo();
        let mut item = entry("long", "A body.");
        item.refs = vec!["src/main.rs".to_string()];
        item.body = "x".repeat(crate::knowledge::BODY_MAX);
        let path = root.join(DIR).join("long.md");
        std::fs::write(path, item.render().unwrap()).unwrap();
        let reported = check(&root);
        assert!(!reported.contains("- long:"), "{reported}");
    }

    #[test]
    fn run_reads_its_arguments() {
        let (_tmp, root) = store_of(&rendered(&[("a", entry("A", "An entry."))]));
        assert!(run(&root, &serde_json::json!({"action": "toc"})).is_ok());
        assert!(run(&root, &serde_json::json!({"action": "read", "ids": ["a"]})).is_ok());
        assert!(
            run(
                &root,
                &serde_json::json!({"action": "search", "query": "entry"})
            )
            .is_ok()
        );
        assert_eq!(
            run(&root, &serde_json::json!({"action": "write"})).unwrap_err(),
            "missing string argument `name`"
        );
        assert_eq!(
            run(&root, &serde_json::json!({"action": "nope"})).unwrap_err(),
            "unknown action: nope"
        );
        assert!(
            run(&root, &serde_json::json!({}))
                .unwrap_err()
                .contains("action")
        );
        assert!(
            run(&root, &serde_json::json!({"action": "read"}))
                .unwrap_err()
                .contains("ids")
        );
    }

    #[test]
    fn a_feedback_turn_is_refused_a_change_before_its_arguments_are_read() {
        let (_tmp, root) = store_of(&[]);
        assert_eq!(
            crate::agent::knowledge_tool::run(
                &root,
                &serde_json::json!({"action": "write"}),
                Access::Read
            )
            .unwrap_err(),
            crate::knowledge::READ_ONLY_REFUSAL
        );
    }

    #[test]
    fn a_new_entry_is_written_in_the_layout_and_staged() {
        let (_tmp, root) = staged_repo(&[]);
        let written = run(
            &root,
            &record(
                "",
                "Closing a turn",
                "Closing a turn",
                "What a turn does when it ends.",
            ),
        )
        .unwrap();
        assert_eq!(
            written,
            "Recorded closing-a-turn.\nStaged docs/knowledge/closing-a-turn.md. Knowledge \
             changes are staged by the knowledge tool so they can be committed by the turn's \
             commit. Do not unstage them.\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(DIR).join("closing-a-turn.md")).unwrap(),
            "---\ntitle: Closing a turn\nsummary: What a turn does when it ends.\n---\n"
        );
        assert_eq!(staged(&root), "A  docs/knowledge/closing-a-turn.md");
        // The entry reads back as the one written.
        assert_eq!(
            Store::load(&root).entry("closing-a-turn").unwrap().title,
            "Closing a turn"
        );
    }

    #[test]
    fn a_new_entry_goes_under_a_parent_that_holds_entries() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        let mut args = record("", "b", "B", "A child.");
        args["parent"] = serde_json::json!("a");
        run(&root, &args).unwrap();
        assert!(root.join(DIR).join("a/b.md").is_file());
        assert_eq!(staged(&root), "A  docs/knowledge/a/b.md");

        let mut nowhere = record("", "c", "C", "Orphan.");
        nowhere["parent"] = serde_json::json!("nope");
        assert_eq!(
            run(&root, &nowhere).unwrap_err(),
            "unknown knowledge id: nope"
        );
        // A bare directory has no entry file, so nothing may go under it either.
        std::fs::create_dir_all(root.join(DIR).join("bare")).unwrap();
        let mut bare = record("", "d", "D", "Under a bare dir.");
        bare["parent"] = serde_json::json!("bare");
        assert!(
            run(&root, &bare)
                .unwrap_err()
                .contains("bare cannot hold entries: it has no entry file")
        );
    }

    #[test]
    fn two_creates_of_one_name_at_once_record_one_and_refuse_the_other() {
        let (_tmp, root) = staged_repo(&[]);
        let results: Vec<Result<String, String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..2)
                .map(|n| {
                    let root = &root;
                    scope.spawn(move || run(root, &record("", "x", &format!("T{n}"), "S.")))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        let refused = results.iter().find_map(|r| r.as_ref().err()).unwrap();
        assert_eq!(refused, "x already has that name; pick another");
    }

    #[test]
    fn an_entry_changed_by_hand_is_read_searched_and_patched_and_check_lays_it_out() {
        let mut written = entry("By hand", "Changed by the shell.");
        written.refs = vec!["src/main.rs".to_string()];
        let (_tmp, root) = checked_repo();
        let path = root.join(DIR).join("by-hand.md");
        // The formatter writes `* one` as `- one`: this is the layout it would change.
        std::fs::write(
            &path,
            "---\ntitle: By hand\nsummary: Changed by the shell.\nrefs: src/main.rs\n---\n\n* one\n",
        )
        .unwrap();
        crate::util::test_support::git(&root, &["add", "-A"]);

        let store = Store::load(&root);
        assert_eq!(store.entry("by-hand").unwrap().body, "* one");
        assert!(
            store
                .search("shell")
                .unwrap()
                .contains("- by-hand: By hand")
        );
        let reported = check(&root);
        assert!(
            reported.contains(
                "- by-hand: not laid out as Explorer writes it; `write` it with only its id to \
                 lay it out again"
            ),
            "{reported}"
        );
        // Only its body: the title and the summary come from the file, not from the caller.
        run(
            &root,
            &serde_json::json!({"action": "write", "id": "by-hand", "body": "Two."}),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "---\ntitle: By hand\nsummary: Changed by the shell.\nrefs: src/main.rs\n---\n\nTwo.\n"
        );
        assert!(!check(&root).contains("- by-hand:"), "{}", check(&root));
        // A write of only its id lays an entry back out without changing what it says.
        std::fs::write(
            &path,
            "---\nsummary: Changed by the shell.\ntitle: By hand\nrefs: src/main.rs\n---\n\nTwo.\n",
        )
        .unwrap();
        run(
            &root,
            &serde_json::json!({"action": "write", "id": "by-hand"}),
        )
        .unwrap();
        let store = Store::load(&root);
        assert!(store.in_layout("by-hand"));
        assert_eq!(store.entry("by-hand").unwrap().title, "By hand");
        assert_eq!(store.entry("by-hand").unwrap().body, "Two.");
    }

    #[test]
    fn no_action_panics_on_a_file_it_cannot_read_as_an_entry() {
        let (_tmp, root) = checked_repo();
        let dir = root.join(DIR);
        std::fs::write(dir.join("empty.md"), "").unwrap();
        std::fs::write(dir.join("no-metadata.md"), "Just a body.\n").unwrap();
        std::fs::write(dir.join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
        crate::util::test_support::git(&root, &["add", "-A"]);

        let pages = [
            run(&root, &serde_json::json!({"action": "toc"})).unwrap(),
            run(&root, &serde_json::json!({"action": "toc", "id": "empty"})).unwrap(),
            run(
                &root,
                &serde_json::json!({"action": "read", "ids": ["empty", "no-metadata", "binary"]}),
            )
            .unwrap(),
            run(
                &root,
                &serde_json::json!({"action": "search", "query": "body"}),
            )
            .unwrap(),
            check(&root),
        ];
        assert!(pages[2].contains("(malformed: it has no metadata block)"));
        assert!(pages[2].contains("(malformed: it cannot be read:"));
        assert!(pages[4].contains("- empty: (malformed: it has no metadata block)"));
        assert!(!pages[1].contains("# "), "{}", pages[1]);
    }

    #[test]
    fn rewriting_a_malformed_entry_says_it_started_from_scratch() {
        let (_tmp, root) = staged_repo(&[("x/y", entry("Y", "Why.").render().unwrap())]);
        let mut args = record("x", "", "X", "Ex.");
        args.as_object_mut().unwrap().remove("name");
        let result = run(&root, &args).unwrap();
        assert!(result.starts_with("Rewrote x from scratch"), "{result}");
    }

    #[test]
    fn a_name_a_sibling_already_has_is_refused_and_named() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        assert_eq!(
            run(&root, &record("", "a", "Other", "Other.")).unwrap_err(),
            "a already has that name; pick another"
        );
    }

    #[test]
    fn a_write_with_an_id_changes_only_the_fields_it_is_given() {
        let mut written = entry("A", "An entry.");
        written.refs = vec!["src/a.rs".to_string()];
        written.body = "A body.".to_string();
        let (_tmp, root) = staged_repo(&rendered(&[("a", written)]));
        let changed = run(
            &root,
            &serde_json::json!({"action": "write", "id": "a", "summary": "Another summary."}),
        )
        .unwrap();
        assert!(changed.starts_with("Changed a.\n"), "{changed}");
        assert!(
            run(
                &root,
                &serde_json::json!({"action": "write", "id": "a", "parent": "b"})
            )
            .unwrap_err()
            .contains("`move` puts an entry")
        );
        let store = Store::load(&root);
        let entry = store.entry("a").unwrap();
        assert_eq!(entry.title, "A");
        assert_eq!(entry.summary, "Another summary.");
        assert_eq!(entry.refs, ["src/a.rs"]);
        assert_eq!(entry.body, "A body.");
        assert_eq!(
            staged(&root),
            "M  docs/knowledge/a.md",
            "the entry is staged, not left in the tree"
        );
        assert_eq!(
            run(
                &root,
                &serde_json::json!({"action": "write", "id": "a", "name": "b"})
            )
            .unwrap_err(),
            "`rename` gives an entry another name; `write` changes its text"
        );
    }

    #[test]
    fn a_null_field_is_no_value_and_a_field_of_the_wrong_type_is_refused() {
        let mut written = entry("A", "An entry.");
        written.refs = vec!["src/a.rs".to_string()];
        written.body = "A body.".to_string();
        let (_tmp, root) = staged_repo(&rendered(&[("a", written)]));
        let changed = run(
            &root,
            &serde_json::json!({
                "action": "write", "id": "a", "summary": "Another summary.",
                "body": null, "refs": null, "parent": null, "title": null
            }),
        )
        .unwrap();
        assert!(changed.starts_with("Changed a.\n"), "{changed}");
        let store = Store::load(&root);
        let kept = store.entry("a").unwrap();
        assert_eq!(kept.summary, "Another summary.");
        assert_eq!(kept.refs, ["src/a.rs"]);
        assert_eq!(kept.body, "A body.");
        assert!(
            run(
                &root,
                &serde_json::json!({"action": "write", "id": "a", "body": 3})
            )
            .unwrap_err()
            .contains("`body` is not a string")
        );
        assert!(
            run(
                &root,
                &serde_json::json!({"action": "write", "id": "a", "refs": "src/a.rs"})
            )
            .unwrap_err()
            .contains("`refs` is not a list")
        );
        assert!(
            run(
                &root,
                &serde_json::json!({"action": "write", "name": "b", "title": "B", "summary": "s", "parent": 4})
            )
            .unwrap_err()
            .contains("`parent` is not a string")
        );
        assert!(!root.join(DIR).join("b.md").exists());
    }

    #[test]
    fn a_body_over_the_hint_is_stored_with_a_note_and_one_over_the_ceiling_is_refused() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        let mut args = record("", "b", "B", "A new entry.");
        args["body"] = serde_json::json!("x".repeat(crate::knowledge::BODY_HINT));
        let recorded = run(&root, &args).unwrap();
        assert!(!recorded.contains("read best"), "{recorded}");

        args["name"] = serde_json::json!("c");
        args["body"] = serde_json::json!("x".repeat(crate::knowledge::BODY_HINT + 1));
        let recorded = run(&root, &args).unwrap();
        assert!(
            recorded.contains("3001 characters; entries read best around 2000"),
            "{recorded}"
        );

        let changed = run(
            &root,
            &serde_json::json!({"action": "write", "id": "c", "body": "y".repeat(crate::knowledge::BODY_HINT + 5)}),
        )
        .unwrap();
        assert!(changed.starts_with("Changed c."), "{changed}");
        assert!(changed.contains("3005 characters"), "{changed}");

        let retitled = run(
            &root,
            &serde_json::json!({"action": "write", "id": "c", "title": "C2"}),
        )
        .unwrap();
        assert!(!retitled.contains("read best"), "{retitled}");

        args["name"] = serde_json::json!("d");
        args["body"] = serde_json::json!("x".repeat(crate::knowledge::BODY_MAX + 1));
        let refused = run(&root, &args).unwrap_err();
        assert!(refused.contains("longer than 5000 characters"), "{refused}");
        assert!(refused.contains("`parent`"), "{refused}");
        assert!(!root.join(DIR).join("d.md").exists());
    }

    #[test]
    fn a_null_id_is_no_id_so_the_write_records_a_new_entry() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        let mut args = record("", "b", "B", "A new entry.");
        args["id"] = serde_json::Value::Null;
        let recorded = run(&root, &args).unwrap();
        assert!(recorded.starts_with("Recorded b."), "{recorded}");
        assert!(root.join(DIR).join("b.md").is_file());
    }

    #[test]
    fn a_bad_field_of_a_readable_entry_is_refused_without_the_malformed_note() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        assert_eq!(
            run(
                &root,
                &serde_json::json!({"action": "write", "id": "a", "title": ""})
            )
            .unwrap_err(),
            "`title` is empty"
        );
    }

    #[test]
    fn a_file_with_no_metadata_is_repaired_with_a_whole_entry() {
        let (_tmp, root) = staged_repo(&[("a", "* not an entry".to_string())]);
        let error = run(
            &root,
            &serde_json::json!({"action": "write", "id": "a", "summary": "s"}),
        )
        .unwrap_err();
        assert!(error.contains("has no readable entry"), "{error}");
        run(
            &root,
            &serde_json::json!({"action": "write", "id": "a", "title": "A", "summary": "A summary."}),
        )
        .unwrap();
        assert!(Store::load(&root).entry("a").is_ok());
    }

    #[test]
    fn a_body_the_formatter_would_rewrite_is_stored_as_the_formatter_writes_it() {
        let (_tmp, root) = staged_repo(&[]);
        let mut args = record("", "lists", "Lists", "A list.");
        args["body"] = serde_json::json!("* one\n* two");
        run(&root, &args).unwrap();
        let text = std::fs::read_to_string(root.join(DIR).join("lists.md")).unwrap();
        assert!(text.ends_with("\n- one\n- two\n"), "{text}");
    }

    #[test]
    fn a_delete_stages_the_tracked_files_even_when_an_untracked_one_goes_too() {
        let (_tmp, root) = staged_repo(&rendered(&[("x", entry("X", "An entry."))]));
        let loose = root.join(DIR).join("x").join("loose.md");
        std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
        std::fs::write(&loose, entry("Loose", "Untracked.").render().unwrap()).unwrap();
        run(&root, &serde_json::json!({"action": "delete", "id": "x"})).unwrap();
        assert_eq!(staged(&root), "D  docs/knowledge/x.md");
    }

    #[test]
    fn a_delete_removes_the_entry_and_its_children_and_stages_them_all() {
        let (_tmp, root) = staged_repo(&rendered(&[
            ("a", entry("A", "An entry.")),
            ("a/b", entry("B", "A child.")),
            ("a/b/c", entry("C", "A grandchild.")),
            ("keep", entry("K", "Kept.")),
        ]));
        let removed = run(&root, &serde_json::json!({"action": "delete", "id": "a"})).unwrap();
        assert!(removed.starts_with("Removed a, a/b, a/b/c.\n"), "{removed}");
        assert!(!root.join(DIR).join("a.md").exists());
        assert!(
            !root.join(DIR).join("a").exists(),
            "its directory went with it"
        );
        assert!(root.join(DIR).join("keep.md").is_file());
        assert_eq!(
            staged(&root),
            "D  docs/knowledge/a.md\nD  docs/knowledge/a/b.md\nD  docs/knowledge/a/b/c.md"
        );
        assert_eq!(
            run(&root, &serde_json::json!({"action": "delete", "id": "a"})).unwrap_err(),
            "unknown knowledge id: a"
        );
    }

    #[test]
    fn a_rename_moves_everything_and_stages_both_names() {
        let (_tmp, root) = staged_repo(&rendered(&[
            ("a", entry("A", "An entry.")),
            ("a/b", entry("B", "A child.")),
        ]));
        let renamed = run(
            &root,
            &serde_json::json!({"action": "rename", "id": "a", "name": "Z"}),
        )
        .unwrap();
        assert!(renamed.starts_with("Renamed a to z.\n"), "{renamed}");
        for staged in [
            "docs/knowledge/a.md",
            "docs/knowledge/a,",
            "docs/knowledge/z.md",
            "docs/knowledge/z.",
        ] {
            assert!(renamed.contains(staged), "{staged}: {renamed}");
        }
        assert!(root.join(DIR).join("z.md").is_file());
        assert!(root.join(DIR).join("z/b.md").is_file());
        assert!(!root.join(DIR).join("a").exists());
        assert_eq!(
            staged(&root),
            "R  docs/knowledge/a.md -> docs/knowledge/z.md\nR  docs/knowledge/a/b.md -> docs/knowledge/z/b.md"
        );
        let store = Store::load(&root);
        assert_eq!(store.children(Some("z")), ["z/b"]);
    }

    #[test]
    fn a_move_puts_an_entry_under_another_and_refuses_a_cycle() {
        let (_tmp, root) = staged_repo(&rendered(&[
            ("a", entry("A", "An entry.")),
            ("a/b", entry("B", "A child.")),
            ("c", entry("C", "Another entry.")),
        ]));
        let moved = run(
            &root,
            &serde_json::json!({"action": "move", "id": "c", "parent": "a"}),
        )
        .unwrap();
        assert!(moved.starts_with("Moved c to a/c.\n"), "{moved}");
        assert!(root.join(DIR).join("a/c.md").is_file());
        assert!(!root.join(DIR).join("c.md").exists());

        assert_eq!(
            run(
                &root,
                &serde_json::json!({"action": "move", "id": "a", "parent": "a/b"})
            )
            .unwrap_err(),
            "a cannot go under itself"
        );
        assert_eq!(
            run(
                &root,
                &serde_json::json!({"action": "move", "id": "a/b", "parent": "a"})
            )
            .unwrap_err(),
            "a/b already has that name"
        );
        // No parent at all is the top level, where the name may be free again.
        run(&root, &serde_json::json!({"action": "move", "id": "a/b"})).unwrap();
        assert!(root.join(DIR).join("b.md").is_file());
    }

    #[test]
    fn a_move_leaves_no_empty_directory_behind() {
        let (_tmp, root) = staged_repo(&rendered(&[
            ("top", entry("T", "A top entry.")),
            ("top/mid/leaf", entry("L", "A leaf.")),
        ]));
        run(
            &root,
            &serde_json::json!({"action": "move", "id": "top/mid/leaf"}),
        )
        .unwrap();
        assert!(root.join(DIR).join("leaf.md").is_file());
        assert!(!root.join(DIR).join("top/mid").exists());
        assert!(Store::load(&root).children(Some("top")).is_empty());
    }

    #[test]
    fn a_change_refuses_a_store_reached_through_a_link() {
        let (_tmp, root) = temp_root();
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(DIR)).unwrap();
        crate::util::test_support::init_repo(&root);
        let error = run(&root, &record("", "a", "A", "An entry.")).unwrap_err();
        assert!(error.contains("is not a directory of its own"), "{error}");
        assert!(!elsewhere.join("a.md").exists(), "nothing was written");
    }

    #[test]
    fn a_move_into_a_linked_directory_is_refused_before_anything_moves() {
        let (_tmp, root) = staged_repo(&rendered(&[
            ("a", entry("A", "An entry.")),
            ("a/b", entry("B", "A child.")),
        ]));
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(DIR).join("z")).unwrap();
        let error = run(
            &root,
            &serde_json::json!({"action": "rename", "id": "a", "name": "z"}),
        )
        .unwrap_err();
        assert!(error.contains("is a link"), "{error}");
        assert!(root.join(DIR).join("a.md").is_file());
        assert!(root.join(DIR).join("a/b.md").is_file());
        assert!(
            !elsewhere.join("b.md").exists(),
            "nothing was written through the link"
        );
    }

    #[test]
    fn a_delete_takes_everything_in_the_entrys_directory() {
        let (_tmp, root) = entry_with_strays();
        run(&root, &serde_json::json!({"action": "delete", "id": "x"})).unwrap();
        assert!(!root.join(DIR).join("x").exists());
        assert!(!root.join(DIR).join("x.md").exists());
        let status = staged(&root);
        assert!(
            !status.lines().any(|line| !line.starts_with("D ")),
            "{status}"
        );
        assert_eq!(status.lines().count(), 5, "{status}");
        assert!(root.join(DIR).join("keep.md").is_file());
        let report = check(&root);
        assert!(
            !report.contains("- x:") && !report.contains("docs/knowledge/x"),
            "the id is gone, not left as a bare directory: {report}"
        );
    }

    #[test]
    fn a_delete_removes_a_link_where_the_entry_file_is() {
        let (_tmp, root) = staged_repo(&rendered(&[("x/b", entry("B", "A child."))]));
        let link = root.join(DIR).join("x.md");
        std::os::unix::fs::symlink("x/b.md", &link).unwrap();
        run(&root, &serde_json::json!({"action": "delete", "id": "x"})).unwrap();
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "the link was left behind"
        );
        assert!(!root.join(DIR).join("x").exists());
    }

    #[test]
    fn a_move_carries_everything_in_the_entrys_directory() {
        use std::os::unix::ffi::OsStrExt;
        let (_tmp, root) = entry_with_strays();
        run(
            &root,
            &serde_json::json!({"action": "move", "id": "x", "parent": "keep"}),
        )
        .unwrap();
        let dir = root.join(DIR).join("keep/x");
        assert!(root.join(DIR).join("keep/x.md").is_file());
        assert!(dir.join("b.md").is_file());
        assert!(dir.join("notes.txt").is_file());
        assert!(
            std::fs::symlink_metadata(dir.join("link.md"))
                .unwrap()
                .is_symlink()
        );
        assert!(
            dir.as_std_path()
                .join(std::ffi::OsStr::from_bytes(b"bad-\xFF.md"))
                .is_file()
        );
        assert!(!root.join(DIR).join("x").exists());
        assert!(!root.join(DIR).join("x.md").exists());
    }

    #[test]
    fn a_delete_never_follows_a_link_out_of_the_store() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("kept.md"), "not an entry\n").unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join(DIR).join("a")).unwrap();
        let result = run(&root, &serde_json::json!({"action": "delete", "id": "a"}));
        assert!(result.is_ok(), "{result:?}");
        assert!(!root.join(DIR).join("a.md").exists());
        assert!(
            elsewhere.join("kept.md").is_file(),
            "a file outside the store was removed through the link"
        );
        assert!(
            std::fs::symlink_metadata(root.join(DIR).join("a")).is_err(),
            "the link was left behind"
        );
    }

    #[test]
    fn a_read_only_turn_changes_nothing_and_says_where_to_record_it() {
        let (_tmp, root) = staged_repo(&rendered(&[("a", entry("A", "An entry."))]));
        let error = crate::agent::knowledge_tool::run(
            &root,
            &record("", "b", "B", "Another entry."),
            Access::Read,
        )
        .unwrap_err();
        assert!(error.contains("feedback turn"), "{error}");
        assert!(error.contains("closing instruction"), "{error}");
        assert!(!root.join(DIR).join("b.md").exists());
        assert_eq!(staged(&root), "");
        // Reading is what it may do.
        assert!(
            crate::agent::knowledge_tool::run(
                &root,
                &serde_json::json!({"action": "toc"}),
                Access::Read
            )
            .is_ok()
        );
    }

    #[test]
    fn the_schema_offers_a_read_only_turn_only_the_reading_actions() {
        let actions = |access: Access| {
            spec(access).schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .iter()
                .map(|action| action.as_str().unwrap().to_string())
                .collect::<Vec<String>>()
        };
        assert_eq!(actions(Access::Read), ["toc", "read", "search", "check"]);
        assert_eq!(
            actions(Access::Write),
            [
                "toc", "read", "search", "check", "write", "delete", "move", "rename"
            ]
        );
        assert!(
            spec(Access::Read).schema["properties"]
                .get("body")
                .is_none()
        );
        assert!(
            spec(Access::Write).schema["properties"]
                .get("body")
                .is_some()
        );
        assert!(spec(Access::Write).description.contains("staged"));
        assert!(!spec(Access::Read).description.contains("staged"));
    }

    #[test]
    fn only_a_change_is_a_mutation() {
        for action in ["write", "delete", "move", "rename"] {
            assert!(
                is_mutation(&serde_json::json!({"action": action})),
                "{action}"
            );
        }
        for action in ["toc", "read", "search", "check"] {
            assert!(
                !is_mutation(&serde_json::json!({"action": action})),
                "{action}"
            );
        }
        assert!(!is_mutation(&serde_json::json!({})));
    }

    #[test]
    fn staging_waits_out_another_git_process_holding_the_index() {
        let (_tmp, root) = staged_repo(&[]);
        let lock = root.join(".git").join("index.lock");
        std::fs::write(&lock, "").unwrap();
        let held = std::thread::spawn({
            let lock = lock.clone();
            move || {
                std::thread::sleep(crate::knowledge::INDEX_LOCK_WAIT * 3);
                std::fs::remove_file(&lock).unwrap();
            }
        });
        run(&root, &record("", "a", "A", "An entry.")).unwrap();
        held.join().unwrap();
        assert_eq!(staged(&root), "A  docs/knowledge/a.md");
    }

    #[test]
    fn a_file_the_store_could_not_stage_says_the_change_stands() {
        let (_tmp, root) = staged_repo(&[]);
        let lock = root.join(".git").join("index.lock");
        std::fs::write(&lock, "").unwrap();
        let error = run(&root, &record("", "a", "A", "An entry.")).unwrap_err();
        std::fs::remove_file(&lock).unwrap();
        assert!(
            error.contains("the change was made but not staged"),
            "{error}"
        );
        assert!(root.join(DIR).join("a.md").is_file());
    }

    /// What `check` reports about `root`.
    fn check(root: &camino::Utf8Path) -> String {
        run(root, &serde_json::json!({"action": "check"})).unwrap()
    }

    #[test]
    fn check_passes_a_base_whose_refs_name_the_code() {
        let (_tmp, root) = checked_repo();
        assert_eq!(
            check(&root),
            "The knowledge base checks out: 1 entry, none with a problem.\n"
        );
        let (empty_tmp, empty) = temp_root();
        assert_eq!(check(&empty), "No knowledge recorded yet.\n");
        drop(empty_tmp);
    }

    #[test]
    fn check_reports_every_kind_of_problem() {
        let (_tmp, root) = checked_repo();
        let dir = root.join(DIR);
        // An entry whose path is gone and whose symbol nothing holds.
        let mut stale = entry("Stale", "It names code that is gone.");
        stale.refs = vec!["src/gone.rs".to_string(), "NoSuchSymbol".to_string()];
        // An entry that names nothing.
        let bare = entry("Unreferenced", "It names no code.");
        // One that cannot be read, and a directory that holds children but no entry.
        for (id, text) in [
            ("stale", stale.render().unwrap()),
            ("unreferenced", bare.render().unwrap()),
            ("malformed", "No metadata block.\n".to_string()),
            (
                "bare/child",
                entry("A child", "Under a directory without an entry.")
                    .render()
                    .unwrap(),
            ),
        ] {
            let path = dir.join(format!("{id}.md"));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        crate::util::test_support::git(&root, &["add", "-A"]);
        let reported = check(&root);
        for expected in [
            "- bare: (malformed: it has no entry file) (1 child)",
            "- malformed: (malformed: it has no metadata block)",
            "- stale: refs src/gone.rs, which does not exist",
            "- stale: refs NoSuchSymbol, which no file holds",
            "- unreferenced: no refs, so nothing names the code it describes",
            "- bare/child: no refs, so nothing names the code it describes",
        ] {
            assert!(reported.contains(expected), "{expected}\n{reported}");
        }
        // The entry that names code that exists is not reported.
        assert!(!reported.contains("- good:"), "{reported}");
        assert!(
            reported.starts_with("Knowledge check: 6 problems"),
            "{reported}"
        );
    }

    #[test]
    fn check_explains_a_path_and_a_symbol_joined_into_one_ref() {
        let (_tmp, root) = checked_repo();
        let mut joined = entry("Joined", "It joins a path and a symbol.");
        joined.refs = vec!["src/main.rs::ToolContext".to_string()];
        std::fs::write(root.join(DIR).join("joined.md"), joined.render().unwrap()).unwrap();
        crate::util::test_support::git(&root, &["add", "-A"]);
        let reported = check(&root);
        assert!(
            reported.contains(
                "- joined: refs src/main.rs::ToolContext, which is a path and a symbol joined; \
                 write them as two refs"
            ),
            "{reported}"
        );
    }

    #[test]
    fn check_finds_a_symbol_in_a_file_the_turn_has_not_committed_yet() {
        let mut good = entry("A good entry", "It names code written in the same turn.");
        good.refs = vec!["src/fresh.rs".to_string(), "FreshSymbol".to_string()];
        let (_tmp, root) = staged_repo(&rendered(&[("good", good)]));
        std::fs::write(root.join("src/fresh.rs"), "fn FreshSymbol() {}\n").unwrap();
        assert_eq!(
            check(&root),
            "The knowledge base checks out: 1 entry, none with a problem.\n"
        );
    }

    #[test]
    fn check_pages_a_long_list_of_problems() {
        let files: Vec<(String, String)> = (0..crate::knowledge::CHECK_MAX_PROBLEMS + 5)
            .map(|i| {
                (
                    format!("e{i:02}"),
                    entry("No refs", "It names no code.").render().unwrap(),
                )
            })
            .collect();
        let files: Vec<(&str, String)> = files
            .iter()
            .map(|(id, text)| (id.as_str(), text.clone()))
            .collect();
        let (_tmp, root) = store_of(&files);
        let first = check(&root);
        assert!(
            first.starts_with(&format!(
                "Knowledge check: {} problems (page 1 of 2).",
                crate::knowledge::CHECK_MAX_PROBLEMS + 5
            )),
            "{first}"
        );
        assert!(first.ends_with("\nMore problems: check page=2\n"));
        let second = run(&root, &serde_json::json!({"action": "check", "page": 2})).unwrap();
        assert_eq!(second.matches("no refs").count(), 5, "{second}");
    }

    #[test]
    fn check_is_offered_to_a_feedback_turn() {
        let actions = spec(Access::Read).schema["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|action| action.as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        assert!(actions.contains(&"check".to_string()));
    }

    #[test]
    fn a_reference_that_is_not_a_string_is_refused() {
        let args = serde_json::json!({"refs": [7]});
        let error = crate::agent::knowledge_tool::fields(&args).unwrap_err();
        assert_eq!(error, "`refs` holds a non-string");
        let args = serde_json::json!({"refs": null});
        let fields = crate::agent::knowledge_tool::fields(&args).unwrap();
        assert_eq!(fields.refs, None);
    }
}
