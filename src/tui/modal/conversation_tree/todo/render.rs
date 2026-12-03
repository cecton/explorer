#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

const PRIORITY_WIDTH: usize = 2;
const STATUS_WIDTH: usize = 11;

pub(crate) fn status_meaning(status: crate::todo::Status) -> &'static str {
    use crate::todo::Status;
    match status {
        Status::Backlog => "filed, nobody looked at it yet",
        Status::Todo => "triaged, waiting for work",
        Status::Closed => "not wanted, or not an issue",
        Status::InProgress => "being worked on",
        Status::Testing => "done, a person has to try it",
        Status::Done => "completed",
    }
}

pub(crate) fn priority_meaning(priority: crate::todo::Priority) -> &'static str {
    use crate::todo::Priority;
    match priority {
        Priority::P0 => "broken now, or blocks using Explorer",
        Priority::P1 => "important, do next",
        Priority::P2 => "normal",
        Priority::P3 => "nice to have",
        Priority::P4 => "someday, an idea",
    }
}

fn status_color(
    status: crate::todo::Status,
    colors: &crate::tui::modal::conversation_tree::render::TreeColors,
) -> crate::tui::theme::Color {
    use crate::todo::Status;
    match status {
        Status::InProgress => colors.running,
        Status::Testing => colors.matched,
        Status::Todo => colors.text,
        Status::Backlog | Status::Closed | Status::Done => colors.dim,
    }
}

fn priority_color(
    priority: crate::todo::Priority,
    colors: &crate::tui::modal::conversation_tree::render::TreeColors,
) -> crate::tui::theme::Color {
    use crate::todo::Priority;
    match priority {
        Priority::P0 => colors.error,
        Priority::P1 => colors.matched,
        Priority::P2 | Priority::P3 => colors.text,
        Priority::P4 => colors.dim,
    }
}

/// Whether a conversation linked to the item has a turn running: derived from the nodes,
/// never stored, so a crash cannot leave it stale.
fn running(state: &crate::tui::state::AppState, item: &crate::todo::Item) -> bool {
    use crate::conversation::NodeStatus;
    let tree = state.conversations.read();
    item.nodes.iter().any(|node| {
        tree.node(node)
            .is_some_and(|node| node.meta.status == Some(NodeStatus::Running))
    })
}

fn progress_text(row: &crate::tui::modal::conversation_tree::todo::TodoRow) -> Option<String> {
    row.progress.map(|(done, total)| format!("{done}/{total}"))
}

fn gutter_width() -> usize {
    PRIORITY_WIDTH
        + 1
        + STATUS_WIDTH
        + crate::tui::modal::conversation_tree::render::GUTTER_GAP.len()
}

fn build_lines(
    store: &crate::todo::TodoStore,
    rows: &[crate::tui::modal::conversation_tree::todo::TodoRow],
    selected: usize,
    pane_width: usize,
) -> (
    Vec<crate::tui::modal::conversation_tree::render::Line>,
    (usize, usize),
) {
    use crate::tui::modal::conversation_tree::render::Line;
    use crate::tui::modal::conversation_tree::render::LineKind;
    let mut lines = Vec::with_capacity(rows.len() + 8);
    let mut span = (0, 0);
    for (index, row) in rows.iter().enumerate() {
        let Some(item) = store.item(&row.id) else {
            continue;
        };
        let (prefix, fold) = crate::tui::modal::conversation_tree::render::row_prefix_parts(
            &row.rails, row.branch, row.fold,
        );
        let label = progress_text(row);
        let label_width = label
            .as_deref()
            .map_or(0, crate::tui::widgets::text_layout::display_width);
        let reserved = gutter_width()
            + crate::tui::widgets::text_layout::display_width(&prefix)
            + crate::tui::widgets::text_layout::display_width(fold)
            + label_width;
        let width = pane_width
            .saturating_sub(reserved + usize::from(label.is_some()))
            .max(1);
        if index != selected {
            lines.push(Line {
                row: index,
                kind: LineKind::Head,
                offset: 0,
                text: crate::tui::widgets::text_layout::truncate(&item.title, width),
            });
            continue;
        }
        let start = lines.len();
        for (i, (offset, text)) in crate::tui::widgets::text_layout::wrap(&item.title, width)
            .into_iter()
            .enumerate()
        {
            lines.push(Line {
                row: index,
                kind: if i == 0 {
                    LineKind::Head
                } else {
                    LineKind::TitleRest
                },
                offset,
                text: text.to_string(),
            });
        }
        if !item.summary.is_empty() && item.summary != item.title {
            for (offset, text) in crate::tui::widgets::text_layout::wrap(&item.summary, width) {
                lines.push(Line {
                    row: index,
                    kind: LineKind::Summary,
                    offset,
                    text: text.to_string(),
                });
            }
        }
        span = (start, lines.len());
    }
    (lines, span)
}

struct Painter<'a> {
    state: &'a crate::tui::state::AppState,
    store: &'a crate::todo::TodoStore,
    rows: &'a [crate::tui::modal::conversation_tree::todo::TodoRow],
    matches: &'a [crate::tui::modal::conversation_tree::todo::Match],
    colors: &'a crate::tui::modal::conversation_tree::render::TreeColors,
    origin: VPPos,
    pane_width: usize,
    selected: usize,
    armed_delete: Option<&'a crate::todo::TodoId>,
}

impl Painter<'_> {
    fn paint_line(
        &self,
        ops: &mut RenderOpIRVec,
        row_offset: usize,
        line: &crate::tui::modal::conversation_tree::render::Line,
        bg: crate::tui::theme::Color,
    ) {
        use crate::tui::modal::conversation_tree::layout::Fold;
        use crate::tui::modal::conversation_tree::render::LineKind;
        let colors = self.colors;
        let row = &self.rows[line.row];
        let Some(item) = self.store.item(&row.id) else {
            return;
        };
        let gutter = if line.row == self.selected {
            colors.selected_gutter
        } else {
            colors.gutter
        };
        let gutter_width = gutter_width();
        let (rails, fold) = crate::tui::modal::conversation_tree::render::row_prefix_parts(
            &row.rails, row.branch, row.fold,
        );
        let fold_column = gutter_width + crate::tui::widgets::text_layout::display_width(&rails);
        let text_column = fold_column + crate::tui::widgets::text_layout::display_width(fold);
        let plain =
            |ops: &mut RenderOpIRVec, column: usize, text: &str, fg: crate::tui::theme::Color| {
                crate::tui::modal::conversation_tree::render::paint_at(
                    ops,
                    self.origin,
                    row_offset,
                    column,
                    text,
                    fg.on(bg),
                );
            };
        match line.kind {
            LineKind::Head => {
                plain(
                    ops,
                    0,
                    &format!("{:<PRIORITY_WIDTH$}", item.priority.as_str()),
                    priority_color(item.priority, colors),
                );
                plain(
                    ops,
                    PRIORITY_WIDTH + 1,
                    item.status.as_str(),
                    status_color(item.status, colors),
                );
                plain(ops, gutter_width, &rails, gutter);
                let fold_fg = if row.fold == Fold::Leaf {
                    gutter
                } else {
                    colors.text
                };
                plain(ops, fold_column, fold, fold_fg);
                if running(self.state, item) {
                    let marker = crate::agent::turn::spinner_char(self.state.spinner_tick);
                    plain(ops, gutter_width - 2, &marker.to_string(), colors.running);
                }
            }
            LineKind::TitleRest | LineKind::Summary => {
                let hangs = self
                    .rows
                    .get(line.row + 1)
                    .is_some_and(|next| next.rails.len() > row.rails.len());
                let continuation =
                    crate::tui::modal::conversation_tree::render::row_continuation_prefix(
                        &row.rails, hangs,
                    );
                plain(ops, gutter_width, &continuation, colors.selected_gutter);
            }
        }
        let fg = match line.kind {
            _ if self.armed_delete == Some(&row.id) => colors.error,
            LineKind::Summary => colors.dim,
            _ if item.status.is_finished() => colors.dim,
            _ => colors.text,
        };
        let matched: &[(usize, usize)] = match (self.matches.get(line.row), line.kind) {
            (Some(found), LineKind::Summary) => &found.summary,
            (Some(found), _) => &found.title,
            (None, _) => &[],
        };
        let mut column = text_column;
        for (text, is_match) in
            crate::tui::modal::conversation_tree::render::segments(&line.text, line.offset, matched)
        {
            let mut style = if is_match { colors.matched } else { fg }.on(bg);
            if is_match {
                style.attribs.underline = Some(tui_style_attrib::Underline);
            }
            crate::tui::modal::conversation_tree::render::paint_at(
                ops,
                self.origin,
                row_offset,
                column,
                text,
                style,
            );
            column += crate::tui::widgets::text_layout::display_width(text);
        }
        if line.kind == LineKind::Head
            && let Some(label) = progress_text(row)
        {
            let column = self
                .pane_width
                .saturating_sub(crate::tui::widgets::text_layout::display_width(&label));
            plain(ops, column, &label, colors.dim);
        }
    }
}

fn paint_choices(
    ops: &mut RenderOpIRVec,
    origin: VPPos,
    size: (usize, usize),
    colors: &crate::tui::modal::conversation_tree::render::TreeColors,
    choices: &[String],
    cursor: usize,
) {
    let (width, rows) = size;
    let first = (cursor + 1).saturating_sub(rows);
    for row_offset in 0..rows {
        let bg = if first + row_offset == cursor {
            colors.selected_bg
        } else {
            colors.pane_bg
        };
        crate::tui::modal::conversation_tree::render::paint_at(
            ops,
            origin,
            row_offset,
            0,
            &" ".repeat(width),
            colors.text.on(bg),
        );
        if let Some(choice) = choices.get(first + row_offset) {
            let text = crate::tui::widgets::text_layout::truncate(choice, width);
            crate::tui::modal::conversation_tree::render::paint_at(
                ops,
                origin,
                row_offset,
                0,
                &text,
                colors.text.on(bg),
            );
        }
    }
}

impl crate::tui::modal::conversation_tree::ConversationTreeComponent {
    pub(crate) fn render_todo_title_row(
        &self,
        ops: &mut RenderOpIRVec,
        pane_box: &FlexBox,
        focused: bool,
        state: &mut crate::tui::state::AppState,
    ) -> usize {
        use crate::tui::state::TodoPending;
        use crate::tui::widgets::title_row::BarColors;
        let colors = BarColors::in_pane(focused, &state.theme);
        match &mut state.todo_view.pending {
            Some(TodoPending::Reason { input, .. }) => {
                return crate::tui::widgets::title_row::render_input_title(
                    ops, pane_box, input, "Reason: ", focused, colors, 1,
                );
            }
            Some(TodoPending::Status(_) | TodoPending::Priority(_)) | None => {}
        }
        if state.todo_view.search_active {
            return crate::tui::widgets::title_row::render_input_title(
                ops,
                pane_box,
                &mut state.todo_view.query,
                "/",
                focused,
                colors,
                1,
            );
        }
        let title = Self::todo_title(state);
        crate::tui::widgets::title_row::render_pane_title(
            ops,
            pane_box,
            &title,
            false,
            &state.theme,
            focused,
        );
        1
    }

    pub(crate) fn render_todo_pane(
        &mut self,
        state: &mut crate::tui::state::AppState,
        origin: VPPos,
        size: VPSize,
        surface: crate::tui::theme::Color,
    ) -> RenderOpIRVec {
        use crate::tui::modal::conversation_tree::render::TreeColors;
        use crate::tui::state::TodoPending;
        let total_rows = size.row_height.as_usize();
        let pane_width = size.col_width.as_usize();
        self.content_origin_row = origin.row_index.as_usize();
        self.content_origin_col = origin.col_index.as_usize();
        self.content_width = pane_width;
        self.line_rows.clear();
        state.todo_view.scroll.page_size = total_rows;
        let colors = TreeColors::of(&state.theme, surface);
        let mut ops = RenderOpIRVec::new();

        let choices: Option<(Vec<String>, usize)> = match &state.todo_view.pending {
            Some(TodoPending::Status(cursor)) => Some((
                crate::todo::Status::ALL
                    .iter()
                    .map(|status| {
                        format!(
                            "{:<STATUS_WIDTH$}  {}",
                            status.as_str(),
                            status_meaning(*status)
                        )
                    })
                    .collect(),
                *cursor,
            )),
            Some(TodoPending::Priority(cursor)) => Some((
                crate::todo::Priority::ALL
                    .iter()
                    .map(|priority| {
                        format!(
                            "{:<PRIORITY_WIDTH$}  {}",
                            priority.as_str(),
                            priority_meaning(*priority)
                        )
                    })
                    .collect(),
                *cursor,
            )),
            _ => None,
        };
        if let Some((choices, cursor)) = choices {
            paint_choices(
                &mut ops,
                origin,
                (pane_width, total_rows),
                &colors,
                &choices,
                cursor,
            );
            return ops;
        }

        let store_handle = std::sync::Arc::clone(&state.todos);
        let store = store_handle.read();
        let (rows, matches) =
            crate::tui::modal::conversation_tree::todo::rows(&store, &state.todo_view);
        let selected = crate::tui::modal::conversation_tree::todo::selected_index(
            &rows,
            state.todo_view.selected.as_ref(),
        );
        let selected_id = rows.get(selected).map(|row| row.id.clone());
        state.todo_view.selected = selected_id.clone();

        if rows.is_empty() {
            let message = if !store.is_loaded() {
                "Loading todo list…"
            } else if state.todo_view.filtering() {
                "No matches"
            } else {
                "(no todo items)"
            };
            crate::tui::modal::conversation_tree::render::paint_message(
                &mut ops,
                origin,
                (pane_width, total_rows),
                message,
                colors.text.on(colors.pane_bg),
            );
            state.todo_view.scroll.scroll_max = 0;
            state.todo_view.scroll.clamp();
            return ops;
        }

        let (lines, span) = build_lines(&store, &rows, selected, pane_width);
        let view = &mut state.todo_view;
        view.scroll.scroll_max = lines.len();
        view.scroll.clamp();
        if view.shown != selected_id && total_rows > 0 {
            let (start, end) = span;
            if end > view.scroll.offset + total_rows {
                view.scroll.offset = end - total_rows;
            }
            if start < view.scroll.offset {
                view.scroll.offset = start;
            }
            view.shown = selected_id;
        }
        let scroll = view.scroll.offset;

        let painter = Painter {
            state,
            store: &store,
            rows: &rows,
            matches: &matches,
            colors: &colors,
            origin,
            pane_width,
            selected,
            armed_delete: state.todo_view.armed_delete.as_ref(),
        };
        for row_offset in 0..total_rows {
            let line = lines.get(scroll + row_offset);
            let bg = if line.is_some_and(|line| line.row == selected) {
                colors.selected_bg
            } else {
                colors.pane_bg
            };
            crate::tui::modal::conversation_tree::render::paint_at(
                &mut ops,
                origin,
                row_offset,
                0,
                &" ".repeat(pane_width),
                colors.text.on(bg),
            );
            let Some(line) = line else {
                continue;
            };
            self.line_rows.push(line.row);
            painter.paint_line(&mut ops, row_offset, line, bg);
        }
        ops
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::todo::Priority;
    use crate::todo::Status;
    use crate::tui::modal::conversation_tree::ConversationTreeComponent;
    use crate::tui::modal::conversation_tree::test_support::todos_with;
    use crate::tui::state::AppState;

    type Data = GlobalData<AppState, crate::signal::AppSignal>;

    struct Screen(Vec<Vec<PixelChar>>);

    impl Screen {
        fn text(&self, row: usize) -> String {
            let line: String = self.0[row]
                .iter()
                .map(|pixel| match pixel {
                    PixelChar::PlainText { display_char, .. } => *display_char,
                    _ => ' ',
                })
                .collect();
            line.trim_end().to_string()
        }

        fn texts(&self) -> Vec<String> {
            (0..self.0.len()).map(|row| self.text(row)).collect()
        }
    }

    fn data_over(store: crate::todo::TodoStore, rows: usize) -> Data {
        use crate::tui::state::TreeMode;
        let mut state = AppState::for_test(camino::Utf8PathBuf::from("/tmp"));
        *state.todos.write() = store;
        state.tree_mode = TreeMode::Todo;
        state.todo_view.scroll.page_size = rows;
        crate::tui::test_support::global_data(state)
    }

    fn frame(
        component: &mut ConversationTreeComponent,
        data: &mut Data,
        cols: u16,
        rows: u16,
    ) -> Screen {
        let size = vp_width(cols) + vp_height(rows);
        let surface = data.state.theme.ui.background;
        let ops = component.render_todo_pane(&mut data.state, vp_col(0) + vp_row(0), size, surface);
        let mut pipeline = render_pipeline!();
        pipeline.push(ZOrder::Normal, ops);
        let mut ofs_buf = OfsBuf::new(Flat2DArray::new_empty(size, PixelChar::Spacer));
        pipeline.compose_render_ops_into_ofs_buf(
            size,
            &mut ofs_buf,
            &mut std::default::Default::default(),
        );
        Screen(
            (0..rows)
                .map(|row| ofs_buf.get_row(vp_row(row)).unwrap().to_vec())
                .collect(),
        )
    }

    #[test]
    fn an_empty_list_says_why() {
        let mut data = data_over(crate::todo::TodoStore::default(), 3);
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 40, 3);
        assert_eq!(screen.texts(), ["Loading todo list…", "", ""]);
        let (_tmp, store, _) = todos_with(&[]);
        let mut data = data_over(store, 3);
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 40, 3);
        assert_eq!(screen.texts(), ["(no todo items)", "", ""]);
        data.state.todo_view.query.set_text("zzz");
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 40, 3);
        assert_eq!(screen.texts(), ["No matches", "", ""]);
    }

    #[test]
    fn rows_show_priority_status_title_progress_and_the_summary_of_the_selection() {
        let (_tmp, mut store, ids) = todos_with(&[
            ("Parent item", None, Status::InProgress, Priority::P1),
            ("Child", Some(0), Status::Done, Priority::P2),
            ("Other", None, Status::Backlog, Priority::P4),
        ]);
        store
            .set_summary(
                &ids[0],
                "what it is about",
                &crate::todo::Origin::user(),
                1_800_000_900,
            )
            .unwrap();
        let mut data = data_over(store, 6);
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 50, 6);
        let texts = screen.texts();
        assert!(texts[0].starts_with("P1 in-progress"), "{texts:?}");
        assert!(texts[0].contains("- Parent item"), "{texts:?}");
        assert!(texts[0].ends_with("1/1"), "{texts:?}");
        assert!(texts[1].contains("what it is about"), "{texts:?}");
        assert!(texts[2].starts_with("P2 done"), "{texts:?}");
        assert!(texts[2].contains("└── Child"), "{texts:?}");
        assert!(texts[3].starts_with("P4 backlog"), "{texts:?}");
    }

    #[test]
    fn a_linked_conversation_with_a_running_turn_shows_a_spinner() {
        use crate::conversation::ConversationTree;
        use crate::conversation::NodeStatus;
        use crate::conversation::metadata::Metadata;
        use crate::util::test_support::temp_root;
        let (_tmp, mut store, ids) =
            todos_with(&[("Item", None, Status::InProgress, Priority::P2)]);
        let (_conv_tmp, root) = temp_root();
        let mut tree = ConversationTree::load(&root);
        let meta = Metadata {
            status: Some(NodeStatus::Running),
            ..Default::default()
        };
        let node = tree
            .create_node(None, 86_401, meta, "prompt", None)
            .unwrap();
        store
            .link_node(&ids[0], &node, &crate::todo::Origin::user(), 1_800_000_800)
            .unwrap();
        let mut data = data_over(store, 2);
        *data.state.conversations.write() = tree;
        data.state.spinner_tick = 0;
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 40, 2);
        let marker = crate::agent::turn::spinner_char(0);
        assert!(screen.text(0).contains(marker), "{:?}", screen.texts());
    }

    #[test]
    fn a_status_picker_lists_every_status_with_its_meaning() {
        use crate::tui::state::TodoPending;
        let (_tmp, store, _) = todos_with(&[("Item", None, Status::Todo, Priority::P2)]);
        let mut data = data_over(store, 8);
        data.state.todo_view.pending = Some(TodoPending::Status(1));
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 60, 8);
        let texts = screen.texts();
        assert!(texts[0].starts_with("backlog"), "{texts:?}");
        assert!(texts[1].contains("triaged, waiting for work"), "{texts:?}");
        assert!(texts[5].starts_with("done"), "{texts:?}");
    }

    #[test]
    fn a_picker_on_a_short_pane_keeps_its_cursor_in_view() {
        let (_tmp, store, _) = todos_with(&[("Item", None, Status::Todo, Priority::P2)]);
        let mut data = data_over(store, 3);
        use crate::tui::state::TodoPending;
        data.state.todo_view.pending = Some(TodoPending::Status(5));
        let screen = frame(&mut ConversationTreeComponent::new(), &mut data, 60, 3);
        let texts = screen.texts();
        assert!(texts[2].starts_with("done"), "{texts:?}");
    }
}
