//! A vertical scrollbar: painting its track and thumb, and turning the mouse over it into
//! a scroll target. It knows only a [`Scroll`] and a box, so a window and a modal panel
//! share it; what the target scrolls is the caller's.
#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scroll {
    pub offset: usize,
    pub page_size: usize,
    pub scroll_max: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub origin_row: usize,
    pub origin_col: usize,
    /// Columns from `origin_col` up to and including the bar, which is column
    /// `origin_col + cols - 1`; a padded window's ends at its right padding, not the pane's edge.
    /// It only locates the bar, since a drag in progress takes every pointer event.
    pub cols: usize,
    /// Rows between `origin_row` and the bar's top, e.g. a header the bar sits under.
    pub first_row: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Scrollbar {
    track: Track,
    dragging: bool,
    /// Set when a drag started on the thumb: the offset and the row it was grabbed at, so the
    /// thumb follows the pointer instead of jumping to it.
    grab: Option<(usize, usize)>,
}

impl Scroll {
    pub fn scroll_to(&mut self, target: usize) {
        self.offset = target;
        self.clamp();
    }

    /// The furthest offset: the one that shows the last page.
    pub fn max_offset(&self) -> usize {
        self.scroll_max.saturating_sub(self.page_size)
    }

    pub fn clamp(&mut self) {
        self.offset = self.offset.min(self.max_offset());
    }

    pub fn at_end(&self) -> bool {
        self.offset >= self.max_offset()
    }

    pub fn thumb_size(&self, rows: usize) -> usize {
        std::cmp::max(1, (rows * self.page_size) / self.scroll_max.max(1))
    }

    pub fn thumb_position(&self, rows: usize, thumb: usize) -> usize {
        if self.scroll_max <= self.page_size {
            0
        } else {
            (self.offset * (rows - thumb)) / self.max_offset()
        }
    }

    fn scroll_from_row(&self, rel_y: usize, rows: usize) -> usize {
        if self.scroll_max <= self.page_size || rows == 0 {
            return 0;
        }
        (rel_y * self.max_offset()) / (rows.saturating_sub(1).max(1))
    }
}

/// The offset that brings rows `first..first + len` into a view of `page` rows scrolled to
/// `offset`, moving it as little as it takes; a span taller than the page shows its start.
pub(crate) fn into_view(offset: usize, first: usize, len: usize, page: usize) -> usize {
    let end = first + len;
    if first < offset {
        first
    } else if end > offset + page {
        (end - page).min(first)
    } else {
        offset
    }
}

impl Scrollbar {
    #[cfg(test)]
    pub fn track(&self) -> Track {
        self.track
    }

    pub fn set_track(&mut self, track: Track) {
        self.track = track;
    }

    /// Whether the bar takes this event. A drag runs until a release reaches it, and a
    /// release can be taken by whatever the pointer was over: the pane beside this one, or
    /// the panel after it closed mid-drag. A press while a drag is on proves that release
    /// was lost, since a held button cannot be pressed again, so the bar drops the drag and
    /// judges the press by where it landed.
    ///
    /// A drag takes every event there is, not only the ones over the track: the pointer
    /// strays off the one-column bar, and a pane is sent the mouse wherever it is as long as
    /// it has the keyboard.
    pub fn takes(&mut self, mouse: &MouseInput) -> bool {
        if self.track.rows == 0 {
            self.end_drag();
            return false;
        }
        if self.dragging && matches!(mouse.kind, MouseInputKind::MouseDown(_)) {
            self.end_drag();
            return self.captures(mouse.pos);
        }
        self.dragging || self.captures(mouse.pos)
    }

    fn end_drag(&mut self) {
        self.dragging = false;
        self.grab = None;
    }

    /// Whether the bar's resting position is at `pos`: its own column, over its rows.
    fn captures(&self, pos: VPPos) -> bool {
        let track = self.track;
        let row = pos.row_index.as_usize();
        let top = track.origin_row + track.first_row;
        track.rows > 0
            && row >= top
            && row < top + track.rows
            && pos.col_index.as_usize() == track.origin_col + track.cols.saturating_sub(1)
    }

    /// Turns a mouse event into a new scroll offset, or `None` when it moves nothing.
    pub fn handle(
        &mut self,
        mouse: &MouseInput,
        scroll: Scroll,
        wheel_step: usize,
    ) -> Option<usize> {
        let track = self.track;
        // Rows count from the bar's own first row, which a caller may put under its content.
        let rel_y = mouse
            .pos
            .row_index
            .as_usize()
            .saturating_sub(track.origin_row + track.first_row);
        let rows = track.rows;
        let scrolls = scroll.scroll_max > scroll.page_size && rows > 0;
        match mouse.kind {
            MouseInputKind::MouseDown(Button::Left) if scrolls => {
                self.dragging = true;
                let thumb = scroll.thumb_size(rows);
                let thumb_at = scroll.thumb_position(rows, thumb);
                if (thumb_at..thumb_at + thumb).contains(&rel_y) {
                    self.grab = Some((scroll.offset, rel_y));
                    None
                } else {
                    self.grab = None;
                    Some(scroll.scroll_from_row(rel_y, rows))
                }
            }
            MouseInputKind::MouseDrag(Button::Left) if self.dragging && scrolls => {
                Some(match self.grab {
                    Some((grab_scroll, grab_row)) => {
                        let thumb = scroll.thumb_size(rows);
                        let travel = (rows - thumb).max(1);
                        let range = scroll.max_offset();
                        let delta_row = (rel_y as isize) - (grab_row as isize);
                        let delta = delta_row * (range as isize) / (travel as isize);
                        ((grab_scroll as isize) + delta).max(0) as usize
                    }
                    None => scroll.scroll_from_row(rel_y, rows),
                })
            }
            MouseInputKind::MouseUp(Button::Left) => {
                self.end_drag();
                None
            }
            MouseInputKind::ScrollUp => Some(scroll.offset.saturating_sub(wheel_step)),
            MouseInputKind::ScrollDown => Some(scroll.offset.saturating_add(wheel_step)),
            _ => None,
        }
    }

    pub fn render(
        &self,
        render_ops: &mut RenderOpIRVec,
        scroll: Scroll,
        theme: &crate::tui::theme::HelixTheme,
    ) {
        let track = self.track;
        if track.rows == 0 {
            return;
        }
        let origin = vp_col(track.origin_col as u16) + vp_row(track.origin_row as u16);
        let bar_col = track.cols.saturating_sub(1);
        let track_bg = theme.ui.scroll_track;
        let thumb_bg = theme.ui.scroll_thumb;

        let sub_rows = track.rows * 2;
        let sub_thumb = scroll.thumb_size(sub_rows);
        let sub_thumb_start = scroll.thumb_position(sub_rows, sub_thumb);

        for row_offset in 0..track.rows {
            let sub_top = row_offset * 2;
            let sub_bot = row_offset * 2 + 1;
            let in_top = sub_top >= sub_thumb_start && sub_top < sub_thumb_start + sub_thumb;
            let in_bot = sub_bot >= sub_thumb_start && sub_bot < sub_thumb_start + sub_thumb;
            let (ch, bg) = match (in_top, in_bot) {
                (true, true) => ('█', thumb_bg),
                (true, false) => ('▀', thumb_bg),
                (false, true) => ('▄', thumb_bg),
                (false, false) => (' ', track_bg),
            };
            let style = bg.on(track_bg);
            *render_ops += RenderOpCommon::MoveCursorPositionRelTo(
                origin,
                vp_col(bar_col as u16) + vp_row((track.first_row + row_offset) as u16),
            );
            *render_ops += RenderOpCommon::ApplyColors(Some(style));
            *render_ops += RenderOpIR::PaintTextWithAttributes(ch.to_string().into(), Some(style));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn into_view_moves_as_little_as_it_takes() {
        assert_eq!(into_view(10, 12, 3, 5), 10, "already shown");
        assert_eq!(into_view(10, 4, 3, 5), 4, "above: its start on top");
        assert_eq!(into_view(10, 14, 3, 5), 12, "below: its end at the bottom");
        assert_eq!(
            into_view(10, 14, 9, 5),
            14,
            "taller than the page: its start"
        );
        assert_eq!(into_view(10, 4, 9, 5), 4);
    }

    fn track(rows: usize) -> Track {
        Track {
            origin_row: 2,
            origin_col: 10,
            cols: 5,
            first_row: 1,
            rows,
        }
    }

    fn bar(rows: usize) -> Scrollbar {
        let mut bar = Scrollbar::default();
        bar.set_track(track(rows));
        bar
    }

    fn at(col: u16, row: u16, kind: MouseInputKind) -> MouseInput {
        MouseInput {
            pos: vp_col(col) + vp_row(row),
            kind,
            maybe_modifier_keys: None,
        }
    }

    const DOWN: MouseInputKind = MouseInputKind::MouseDown(Button::Left);
    const DRAG: MouseInputKind = MouseInputKind::MouseDrag(Button::Left);
    const UP: MouseInputKind = MouseInputKind::MouseUp(Button::Left);

    fn long() -> Scroll {
        Scroll {
            offset: 0,
            page_size: 10,
            scroll_max: 100,
        }
    }

    #[test]
    fn the_bar_captures_its_last_column_over_its_rows() {
        let bar = bar(10);
        assert!(bar.captures(vp_col(14) + vp_row(3)));
        assert!(bar.captures(vp_col(14) + vp_row(12)));
        assert!(
            !bar.captures(vp_col(13) + vp_row(3)),
            "not the bar's column"
        );
        assert!(!bar.captures(vp_col(14) + vp_row(2)), "above the bar");
        assert!(!bar.captures(vp_col(14) + vp_row(13)), "under the bar");
        assert!(!Scrollbar::default().captures(vp_col(0) + vp_row(0)));
    }

    /// A drag takes the pointer anywhere: off the one-column bar, past its rows, into the
    /// pane beside it.
    #[test]
    fn a_dragged_thumb_is_followed_anywhere() {
        let mut bar = bar(10);
        bar.handle(&at(14, 3, DOWN), long(), 3);
        assert!(bar.takes(&at(10, 40, DRAG)));
        assert!(bar.takes(&at(0, 0, DRAG)));
        bar.handle(&at(14, 3, UP), long(), 3);
        assert!(!bar.takes(&at(10, 40, DRAG)), "the release ended the drag");
    }

    #[test]
    fn a_drag_above_the_track_scrolls_to_the_start() {
        let mut bar = bar(10);
        let scroll = Scroll {
            offset: 40,
            ..long()
        };
        assert_eq!(
            bar.handle(&at(14, 7, DOWN), scroll, 3),
            None,
            "grabs the thumb"
        );
        assert!(bar.takes(&at(14, 0, DRAG)));
        assert_eq!(bar.handle(&at(14, 0, DRAG), scroll, 3), Some(0));
    }

    #[test]
    fn a_press_on_the_track_jumps_and_a_press_on_the_thumb_does_not() {
        let mut on_thumb = bar(10);
        assert_eq!(
            on_thumb.handle(&at(14, 3, DOWN), long(), 3),
            None,
            "the thumb"
        );
        let mut on_track = bar(10);
        let target = on_track.handle(&at(14, 12, DOWN), long(), 3);
        assert_eq!(target, Some(90), "the last row of the track is the end");
    }

    #[test]
    fn a_drag_from_the_thumb_moves_by_the_distance_dragged() {
        let mut bar = bar(10);
        bar.handle(&at(14, 3, DOWN), long(), 3);
        let target = bar.handle(&at(14, 7, DRAG), long(), 3);
        assert_eq!(target, Some(4 * 90 / 9));
    }

    #[test]
    fn the_wheel_moves_by_its_step_and_content_that_fits_ignores_presses() {
        let mut bar = bar(10);
        let scroll = Scroll {
            offset: 5,
            ..long()
        };
        assert_eq!(
            bar.handle(&at(14, 3, MouseInputKind::ScrollDown), scroll, 3),
            Some(8)
        );
        assert_eq!(
            bar.handle(&at(14, 3, MouseInputKind::ScrollUp), scroll, 3),
            Some(2)
        );
        let fits = Scroll {
            offset: 0,
            page_size: 10,
            scroll_max: 8,
        };
        assert_eq!(bar.handle(&at(14, 3, DOWN), fits, 3), None);
    }

    /// A release off the track, over the pane beside it or a panel that has closed, never
    /// reaches the bar; the press after it must not scroll, and must select what it lands on.
    #[test]
    fn a_press_after_a_lost_release_is_judged_by_where_it_lands() {
        let mut bar = bar(10);
        bar.handle(&at(14, 3, DOWN), long(), 3);
        assert!(bar.takes(&at(2, 5, DRAG)), "the drag runs off the bar");
        bar.handle(&at(14, 9, DRAG), long(), 3);

        assert!(
            !bar.takes(&at(2, 5, DOWN)),
            "a lost release leaves nothing to drag"
        );
        assert!(bar.takes(&at(14, 9, DOWN)), "the bar itself is the bar's");
    }

    /// A track with no rows is no bar at all: it takes nothing, and a drag it was left in
    /// ends when the next event finds the rows gone.
    #[test]
    fn a_bar_with_no_rows_takes_nothing_and_drops_its_drag() {
        let mut bar = bar(10);
        bar.handle(&at(14, 3, DOWN), long(), 3);
        bar.set_track(track(0));
        assert!(!bar.takes(&at(14, 3, DRAG)));
        bar.set_track(track(10));
        assert!(!bar.takes(&at(2, 5, DRAG)), "the drag is over");
    }
}
