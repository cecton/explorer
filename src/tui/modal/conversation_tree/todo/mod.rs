//! The todo mode of the conversation panel: the item hierarchy as rows, written apart from
//! the node layout because items fold per item, never into threads.
pub(crate) mod input;
pub(crate) mod render;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TodoRow {
    pub id: crate::todo::TodoId,
    /// One entry per level: whether a later sibling still hangs below this row.
    pub rails: Vec<bool>,
    pub fold: crate::tui::modal::conversation_tree::layout::Fold,
    pub branch: crate::tui::modal::conversation_tree::layout::Branch,
    /// Children shown as `finished/total`, when the item has any.
    pub progress: Option<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Match {
    pub id: crate::todo::TodoId,
    pub title: crate::tui::modal::conversation_tree::filter::Ranges,
    pub summary: crate::tui::modal::conversation_tree::filter::Ranges,
}

fn group(status: crate::todo::Status) -> u8 {
    use crate::todo::Status;
    match status {
        Status::InProgress => 0,
        Status::Testing => 1,
        Status::Todo => 2,
        Status::Backlog => 3,
        Status::Done | Status::Closed => 4,
    }
}

fn sorted(store: &crate::todo::TodoStore, ids: &[crate::todo::TodoId]) -> Vec<crate::todo::TodoId> {
    let mut known: Vec<_> = ids
        .iter()
        .filter_map(|id| Some((id, store.item(id)?)))
        .collect();
    // Stable, and the ids come oldest first: age settles what status and priority do not.
    known.sort_by_key(|(_, item)| (group(item.status), item.priority));
    known.into_iter().map(|(id, _)| id.clone()).collect()
}

pub(crate) fn rows(
    store: &crate::todo::TodoStore,
    view: &crate::tui::modal::conversation_tree::state::TodoViewState,
) -> (Vec<TodoRow>, Vec<Match>) {
    use crate::tui::modal::conversation_tree::layout::Branch;
    use crate::tui::modal::conversation_tree::layout::Fold;
    if view.filtering() {
        let matches = filter_items(store, view.query.text());
        let rows = matches
            .iter()
            .map(|found| TodoRow {
                id: found.id.clone(),
                rails: Vec::new(),
                fold: Fold::Leaf,
                branch: Branch::None,
                progress: progress(store, &found.id),
            })
            .collect();
        return (rows, matches);
    }
    let mut rows = Vec::new();
    let mut rails = Vec::new();
    let roots = sorted(store, store.roots());
    for root in &roots {
        push(store, view, root, Branch::None, &mut rails, &mut rows);
    }
    (rows, Vec::new())
}

fn progress(store: &crate::todo::TodoStore, id: &crate::todo::TodoId) -> Option<(usize, usize)> {
    use crate::todo::Status;
    let item = store.item(id)?;
    // A closed child is not wanted, so nothing is left to do for it: it leaves the count.
    let wanted: Vec<_> = item
        .children
        .iter()
        .filter_map(|child| store.item(child))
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

fn push(
    store: &crate::todo::TodoStore,
    view: &crate::tui::modal::conversation_tree::state::TodoViewState,
    id: &crate::todo::TodoId,
    branch: crate::tui::modal::conversation_tree::layout::Branch,
    rails: &mut Vec<bool>,
    out: &mut Vec<TodoRow>,
) {
    use crate::tui::modal::conversation_tree::layout::Branch;
    use crate::tui::modal::conversation_tree::layout::Fold;
    let Some(item) = store.item(id) else {
        return;
    };
    let children = sorted(store, &item.children);
    let fold = match (children.is_empty(), view.collapsed.contains(id)) {
        (true, _) => Fold::Leaf,
        (false, true) => Fold::Collapsed,
        (false, false) => Fold::Expanded,
    };
    out.push(TodoRow {
        id: id.clone(),
        rails: rails.clone(),
        fold,
        branch,
        progress: progress(store, id),
    });
    if fold != Fold::Expanded {
        return;
    }
    let last = children.len() - 1;
    for (index, child) in children.iter().enumerate() {
        let branch = if index == last {
            Branch::LastStart
        } else {
            Branch::Start
        };
        rails.push(index != last);
        push(store, view, child, branch, rails, out);
        rails.pop();
    }
}

/// The items holding every word of `text` in their title or their summary, best match
/// first, then newest first.
fn filter_items(store: &crate::todo::TodoStore, text: &str) -> Vec<Match> {
    use crate::util::fuzzy::{Kind, Query};
    let mut query = Query::new(Kind::Substring);
    query.set(text);
    let mut indices = Vec::new();
    let mut scored: Vec<(u32, Match)> = store
        .items()
        .filter_map(|(id, item)| {
            let haystack = if item.summary.is_empty() {
                item.title.clone()
            } else {
                format!("{}\n{}", item.title, item.summary)
            };
            let score = query.score_and_occurrences(&haystack, &mut indices)?;
            let (title, summary) = crate::tui::modal::conversation_tree::filter::matched_ranges(
                &haystack,
                item.title.len(),
                &indices,
            );
            Some((
                score,
                Match {
                    id: id.clone(),
                    title,
                    summary,
                },
            ))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.id.cmp(&a.1.id)));
    scored.into_iter().map(|(_, found)| found).collect()
}

/// The row the selection sits on; the first when it names nothing shown.
pub(crate) fn selected_index(rows: &[TodoRow], selected: Option<&crate::todo::TodoId>) -> usize {
    selected
        .and_then(|id| rows.iter().position(|row| &row.id == id))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Priority;
    use crate::todo::Status;
    use crate::tui::modal::conversation_tree::layout::Branch;
    use crate::tui::modal::conversation_tree::layout::Fold;
    use crate::tui::modal::conversation_tree::test_support::todos_with;

    fn titles(store: &crate::todo::TodoStore, rows: &[TodoRow]) -> Vec<String> {
        rows.iter()
            .map(|row| store.item(&row.id).unwrap().title.clone())
            .collect()
    }

    #[test]
    fn siblings_sort_by_status_group_then_priority_then_age() {
        let (_tmp, store, _) = todos_with(&[
            ("backlog p0", None, Status::Backlog, Priority::P0),
            ("todo p3 old", None, Status::Todo, Priority::P3),
            ("todo p3 new", None, Status::Todo, Priority::P3),
            ("todo p1", None, Status::Todo, Priority::P1),
            ("testing", None, Status::Testing, Priority::P4),
            ("in progress", None, Status::InProgress, Priority::P4),
        ]);
        let view = crate::tui::modal::conversation_tree::state::TodoViewState::default();
        let (rows, _) = rows(&store, &view);
        assert_eq!(
            titles(&store, &rows),
            [
                "in progress",
                "testing",
                "todo p1",
                "todo p3 old",
                "todo p3 new",
                "backlog p0"
            ]
        );
    }

    #[test]
    fn finished_items_stay_listed_after_the_open_ones_under_their_parent() {
        let (_tmp, store, _) = todos_with(&[
            ("closed", None, Status::Closed, Priority::P4),
            ("open", None, Status::Todo, Priority::P4),
            ("parent", None, Status::Done, Priority::P2),
            ("done child", Some(2), Status::Done, Priority::P0),
            ("open child", Some(2), Status::Todo, Priority::P4),
        ]);
        let view = crate::tui::modal::conversation_tree::state::TodoViewState::default();
        let (shown, _) = rows(&store, &view);
        assert_eq!(
            titles(&store, &shown),
            ["open", "parent", "open child", "done child", "closed"]
        );
    }

    #[test]
    fn children_hang_below_their_parent_with_rails_folds_and_progress() {
        let (_tmp, store, ids) = todos_with(&[
            ("parent", None, Status::Todo, Priority::P2),
            ("first", Some(0), Status::Done, Priority::P2),
            ("second", Some(0), Status::Todo, Priority::P2),
        ]);
        let mut view = crate::tui::modal::conversation_tree::state::TodoViewState::default();
        let (shown, _) = rows(&store, &view);
        assert_eq!(titles(&store, &shown), ["parent", "second", "first"]);
        assert_eq!(shown[0].fold, Fold::Expanded);
        assert_eq!(shown[0].progress, Some((1, 2)));
        assert_eq!(shown[1].rails, [true]);
        assert_eq!(shown[1].branch, Branch::Start);
        assert_eq!(shown[2].rails, [false]);
        assert_eq!(shown[2].branch, Branch::LastStart);

        view.collapsed.insert(ids[0].clone());
        let (shown, _) = rows(&store, &view);
        assert_eq!(titles(&store, &shown), ["parent"]);
        assert_eq!(shown[0].fold, Fold::Collapsed);
    }

    #[test]
    fn closed_children_leave_the_progress_count() {
        let (_tmp, store, _) = todos_with(&[
            ("parent", None, Status::Todo, Priority::P2),
            ("done", Some(0), Status::Done, Priority::P2),
            ("closed", Some(0), Status::Closed, Priority::P2),
            ("open", Some(0), Status::Todo, Priority::P2),
            ("only closed", None, Status::Todo, Priority::P2),
            ("closed alone", Some(4), Status::Closed, Priority::P2),
        ]);
        let view = crate::tui::modal::conversation_tree::state::TodoViewState::default();
        let (shown, _) = rows(&store, &view);
        let progress_of = |title: &str| {
            shown
                .iter()
                .find(|row| store.item(&row.id).unwrap().title == title)
                .unwrap()
                .progress
        };
        assert_eq!(progress_of("parent"), Some((1, 2)));
        assert_eq!(progress_of("only closed"), None);
    }

    #[test]
    fn a_filter_lists_the_matches_flat_over_title_and_summary() {
        let (_tmp, mut store, ids) = todos_with(&[
            ("Fix the parser", None, Status::Todo, Priority::P2),
            ("Other", Some(0), Status::Todo, Priority::P2),
        ]);
        store
            .set_summary(
                &ids[1],
                "parser crash",
                &crate::todo::Origin::user(),
                1_800_000_500,
            )
            .unwrap();
        let mut view = crate::tui::modal::conversation_tree::state::TodoViewState::default();
        view.query.set_text("parser");
        let (shown, matches) = rows(&store, &view);
        assert_eq!(shown.len(), 2);
        assert!(shown.iter().all(|row| row.rails.is_empty()));
        let first = matches.iter().find(|found| found.id == ids[0]).unwrap();
        assert_eq!(first.title, [(8, 14)]);
        let second = matches.iter().find(|found| found.id == ids[1]).unwrap();
        assert!(second.title.is_empty());
        assert_eq!(second.summary, [(0, 6)]);
    }

    #[test]
    fn a_finished_item_matches_a_filter_like_the_hierarchy_lists_it() {
        let (_tmp, store, _) = todos_with(&[
            ("alpha done", None, Status::Done, Priority::P2),
            ("open child", Some(0), Status::Todo, Priority::P2),
        ]);
        let view = crate::tui::modal::conversation_tree::state::TodoViewState {
            query: {
                let mut query = crate::tui::widgets::input_line::InputLine::new();
                query.set_text("alpha");
                query
            },
            ..Default::default()
        };
        let (shown, _) = rows(&store, &view);
        assert_eq!(titles(&store, &shown), ["alpha done"]);
    }
}
