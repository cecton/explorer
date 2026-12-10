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

/// How the detail area's rows divide between the fixed block, the gap under it and the body:
/// the block takes what it needs and is cut from the bottom when the area cannot hold it, so
/// the `commit` row is always there. The gap is only there when the body gets a row under it.
pub(crate) fn split_detail(block: usize, detail_rows: usize, gap: usize) -> (usize, usize, usize) {
    let block_rows = block.min(detail_rows);
    let rest = detail_rows - block_rows;
    let gap = if rest > gap { gap } else { 0 };
    (block_rows, gap, rest - gap)
}
