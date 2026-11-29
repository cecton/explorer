/// How the window's rows split between the list of commits and the header under it: the
/// list takes 40%, its share capped at the number of commits it can hold, and a window too
/// short for a 3-row list shows only the list.
pub(crate) fn split_rows(total_rows: usize) -> (usize, usize) {
    let list = (total_rows * 2 / 5).min(crate::tui::panes::git_log::LOG_LIST_LIMIT);
    if list < 3 {
        (total_rows, 0)
    } else {
        (list, total_rows - list)
    }
}

/// How the detail area's rows divide between the fixed block and the body under it: the
/// block takes what it needs and is cut from the bottom when the area cannot hold it, so
/// the `commit` row is always there and the body gets whatever is left over.
pub(crate) fn split_detail(block: usize, detail_rows: usize) -> (usize, usize) {
    let block_rows = block.min(detail_rows);
    (block_rows, detail_rows - block_rows)
}
