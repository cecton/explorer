#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// The tag colors stand out on any surface: the list previews the themes of one side, so a
/// color taken from a theme would vanish on exactly the side it names.
const DARK_TAG: crate::tui::theme::Color = crate::tui::theme::Color::from_u8(0x4c, 0x5a, 0xb8);
const LIGHT_TAG: crate::tui::theme::Color = crate::tui::theme::Color::from_u8(0xe0, 0xb0, 0x40);

/// Opens the theme picker over the panes, its selection on the theme in force.
pub fn open(state: &mut crate::tui::state::AppState) {
    use crate::tui::modal::Modal;
    use crate::tui::theme::HelixTheme;
    state.saved_theme = state.theme.clone();
    state.theme_picker_light = state.theme.is_light().unwrap_or(false);
    let side: Vec<String> = HelixTheme::theme_names_of(state.theme_picker_light)
        .iter()
        .map(|name| name.to_string())
        .collect();
    state.theme_picker.selected = side
        .iter()
        .find(|name| name.as_str() == state.theme.name())
        .cloned();
    state.theme_picker.results = side;
    state.theme_picker.query.clear();
    state.theme_picker.scroll_offset = 0;
    Modal::open(state, Modal::ThemePicker);
}

/// Hands `input_event` to the theme picker, the modal in front.
pub fn handle(state: &mut crate::tui::state::AppState, input_event: &InputEvent) {
    use crate::tui::modal::Modal;
    match input_event {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        }) => {
            state.theme = state.saved_theme.clone();
            Modal::close(state);
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Enter),
        }) => {
            state.saved_theme = state.theme.clone();
            Modal::close(state);
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Tab | SpecialKey::BackTab),
        }) => {
            state.theme_picker_light = !state.theme_picker_light;
            refilter(state);
            return;
        }
        _ => {}
    }

    if state.theme_picker.query.handle_key(input_event) {
        refilter(state);
        return;
    }
    if !crate::tui::modal::list::wheel_outside(state, input_event) {
        let page = crate::tui::modal::list::page_size(state);
        if state.theme_picker.navigate(input_event, page) {
            preview_selected_theme(state);
        }
    }
}

fn refilter(state: &mut crate::tui::state::AppState) {
    let query = state.theme_picker.query.text().to_string();
    state.theme_picker.results = run_theme_name_match(&query, state.theme_picker_light);
    state.theme_picker.selected = state.theme_picker.results.first().cloned();
    state.theme_picker.scroll_offset = 0;
    preview_selected_theme(state);
}

pub fn tag(light: bool) -> crate::tui::widgets::input_box::Tag<'static> {
    use crate::tui::widgets::input_box::Tag;
    if light {
        Tag {
            text: "Light",
            color: LIGHT_TAG,
        }
    } else {
        Tag {
            text: "Dark",
            color: DARK_TAG,
        }
    }
}

/// The theme the picker highlights, put in force: the picker previews as it moves.
fn preview_selected_theme(state: &mut crate::tui::state::AppState) {
    use crate::tui::theme::HelixTheme;
    let Some(name) = state.theme_picker.selected.clone() else {
        return;
    };
    if let Some(theme) = HelixTheme::from_name(&name) {
        state.theme = theme;
    }
}

pub fn run_theme_name_match(text: &str, light: bool) -> Vec<String> {
    use crate::tui::theme::HelixTheme;
    use crate::util::fuzzy::Kind;
    let names = HelixTheme::theme_names_of(light);
    crate::util::fuzzy::ranked(
        Kind::Plain,
        text,
        names.iter().map(|name| (name.to_string(), *name)),
    )
    .unwrap_or_else(|| names.iter().map(|name| name.to_string()).collect())
}

/// Paints the theme picker's list.
pub fn render(
    state: &mut crate::tui::state::AppState,
    painter: &mut crate::tui::widgets::fuzzy_picker::FuzzyPicker,
    list: &crate::tui::modal::ModalBox,
) -> RenderOpIRVec {
    use crate::tui::widgets::fuzzy_picker::{PickerColors, PickerRow};
    let view = crate::tui::modal::list::visible(&mut state.theme_picker, list.rows);
    let rows: Vec<PickerRow> = state.theme_picker.results[view.range]
        .iter()
        .map(PickerRow::plain)
        .collect();
    crate::tui::modal::list::paint_rows(
        PickerColors::in_overlay(&state.theme),
        painter,
        state.theme_picker.query.text(),
        &rows,
        Some(view.selected),
        list,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_query_lists_every_theme_of_the_side() {
        use crate::tui::theme::HelixTheme;
        for light in [false, true] {
            assert_eq!(
                run_theme_name_match("", light).len(),
                HelixTheme::theme_names_of(light).len()
            );
        }
    }

    /// A query narrows the list and ranks the exact name first.
    #[test]
    fn a_query_keeps_the_names_that_match_best_first() {
        let names = run_theme_name_match("gruvbox", false);
        assert!(!names.is_empty());
        assert!(names[0].starts_with("gruvbox"), "{:?}", names[0]);
        assert!(names.iter().all(|name| name.contains("gruvbox")));
    }

    fn tab() -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Tab),
        })
    }

    #[test]
    fn the_picker_opens_on_the_side_of_the_current_theme() {
        use crate::tui::theme::HelixTheme;
        let mut state = crate::tui::state::AppState::blank_for_test();
        state.theme = HelixTheme::from_name("catppuccin_latte").expect("bundled theme");
        open(&mut state);
        assert!(state.theme_picker_light);
        assert_eq!(
            state.theme_picker.selected.as_deref(),
            Some("catppuccin_latte")
        );
    }

    #[test]
    fn tab_switches_the_side_and_refilters_with_the_query() {
        use crate::tui::theme::HelixTheme;
        let mut state = crate::tui::state::AppState::blank_for_test();
        state.theme = HelixTheme::from_name("catppuccin_mocha").expect("bundled theme");
        open(&mut state);
        assert!(!state.theme_picker_light);
        for c in "catppuccin".chars() {
            handle(
                &mut state,
                &InputEvent::Keyboard(KeyPress::Plain {
                    key: Key::Character(c),
                }),
            );
        }
        assert!(
            !state
                .theme_picker
                .results
                .iter()
                .any(|n| n == "catppuccin_latte")
        );

        handle(&mut state, &tab());
        assert!(state.theme_picker_light);
        assert_eq!(state.theme_picker.query.text(), "catppuccin");
        assert_eq!(state.theme_picker.results, vec!["catppuccin_latte"]);
        assert_eq!(
            state.theme_picker.selected.as_deref(),
            Some("catppuccin_latte")
        );
        assert_eq!(state.theme.name(), "catppuccin_latte");

        handle(&mut state, &tab());
        assert!(!state.theme_picker_light);
        assert!(
            state
                .theme_picker
                .results
                .iter()
                .any(|n| n == "catppuccin_mocha")
        );
    }
}
