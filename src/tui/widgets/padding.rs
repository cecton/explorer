//! The one `padding` setting, turned into the space a window leaves around the text it shows:
//! `n` rows above it or between its parts, and `2n` columns at each side, cells being about
//! twice as tall as they are wide. A small pane gives its padding up before its text.

pub(crate) fn side(padding: usize, width: usize) -> usize {
    padding.saturating_mul(2).min(width.saturating_sub(1) / 4)
}

pub(crate) fn top(padding: usize, rows: usize) -> usize {
    padding.min(rows / 5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sides_take_twice_the_padding_up_to_a_quarter_of_the_pane() {
        assert_eq!(side(1, 80), 2);
        assert_eq!(side(3, 80), 6);
        assert_eq!(side(0, 80), 0);
        assert_eq!(side(3, 9), 2);
        assert_eq!(side(1, 4), 0);
        assert_eq!(side(1, 0), 0);
    }

    #[test]
    fn a_gap_takes_the_padding_up_to_a_fifth_of_the_rows() {
        assert_eq!(top(1, 20), 1);
        assert_eq!(top(3, 20), 3);
        assert_eq!(top(3, 10), 2);
        assert_eq!(top(1, 4), 0);
        assert_eq!(top(0, 20), 0);
    }
}
