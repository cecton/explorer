//! A double click is two presses on the same target within `DOUBLE_CLICK`: what counts as
//! the same target (a row, a grapheme) is the caller's.

pub(crate) const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DoubleClick<T> {
    last: Option<(std::time::Instant, T)>,
}

impl<T: Copy + PartialEq> DoubleClick<T> {
    /// Whether a press on `target` at `now` is the second of a double click. A double click
    /// ends the pair, so the press after it starts another.
    pub(crate) fn press(&mut self, target: T, now: std::time::Instant) -> bool {
        let double = self
            .last
            .is_some_and(|(at, last)| last == target && now.duration_since(at) < DOUBLE_CLICK);
        self.last = (!double).then_some((now, target));
        double
    }

    pub(crate) fn clear(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_quick_presses_on_one_target_are_a_double_click_and_end_the_pair() {
        let start = std::time::Instant::now();
        let mut click = DoubleClick::default();
        assert!(!click.press(3, start));
        assert!(click.press(3, start + DOUBLE_CLICK / 2));
        assert!(
            !click.press(3, start + DOUBLE_CLICK / 2),
            "a third press starts over"
        );
        assert!(!click.press(4, start + DOUBLE_CLICK / 2), "another target");
        assert!(!click.press(4, start + DOUBLE_CLICK * 2), "too late");
    }
}
