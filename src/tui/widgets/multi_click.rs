//! A run of clicks is presses on the same target, each within `MULTI_CLICK` of the one
//! before: what counts as the same target (a row, a grapheme, a cell) is the caller's.

use std::time::{Duration, Instant};

pub(crate) const MULTI_CLICK: Duration = Duration::from_millis(400);

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct MultiClick<T> {
    last: Option<(Instant, T)>,
    count: u8,
}

impl<T: Copy + PartialEq> MultiClick<T> {
    /// The place of a press on `target` at `now` in its run: 1 for a single click, 2 for
    /// a double, and so on.
    pub(crate) fn press(&mut self, target: T, now: Instant) -> u8 {
        let repeated = self
            .last
            .is_some_and(|(at, last)| last == target && now.duration_since(at) < MULTI_CLICK);
        self.count = if repeated {
            self.count.saturating_add(1)
        } else {
            1
        };
        self.last = Some((now, target));
        self.count
    }

    pub(crate) fn clear(&mut self) {
        *self = Self {
            last: None,
            count: 0,
        };
    }

    /// Keeps the run open however long a test takes before its next press.
    #[cfg(test)]
    pub(crate) fn hold_open(&mut self) {
        if let Some((at, _)) = self.last.as_mut() {
            *at = Instant::now() + Duration::from_secs(60);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_count_only_while_they_repeat_on_one_target_in_time() {
        let mut clicks = MultiClick::default();
        let start = Instant::now();
        let step = MULTI_CLICK / 4;
        assert_eq!(clicks.press(3, start), 1);
        assert_eq!(clicks.press(3, start + step), 2);
        assert_eq!(clicks.press(3, start + step * 2), 3);
        assert_eq!(clicks.press(4, start + step * 3), 1, "another target");
        assert_eq!(
            clicks.press(4, start + step * 3 + MULTI_CLICK),
            1,
            "too late"
        );
        clicks.clear();
        assert_eq!(
            clicks.press(4, start + step * 3 + MULTI_CLICK + step),
            1,
            "a cleared run starts over"
        );
    }
}
