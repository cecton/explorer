//! The `/` `?` search bar a file preview and a commit diff open in their title bar: the input
//! being typed, the committed search it edits, and the error the title bar shows for a while.
//! Esc closes the input and keeps the committed search, as in less and vim.

#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

#[derive(Clone, Default)]
pub struct SearchBar {
    /// The key the input was opened with, which its prompt shows.
    pub direction: crate::tui::state::SearchDirection,
    pub input: Option<crate::tui::widgets::input_line::InputLine>,
    pub search: Option<crate::tui::state::TextSearch>,
    pub error: Option<crate::tui::notice::Notice>,
}

/// What a key did to an open search bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarKey {
    /// Enter: the caller commits the pattern.
    Commit,
    Closed,
    Edited,
}

impl SearchBar {
    pub(crate) fn is_open(&self) -> bool {
        self.input.is_some()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.input.is_none() && self.search.is_none() && self.error.is_none()
    }

    /// Opens the input on the committed pattern, so `/` then Enter searches it again.
    pub(crate) fn open(&mut self, direction: crate::tui::state::SearchDirection) {
        let pattern = self
            .search
            .as_ref()
            .map(|search| search.pattern.clone())
            .unwrap_or_default();
        self.direction = direction;
        self.input = Some(crate::tui::widgets::input_line::InputLine::with_text(
            pattern,
        ));
    }

    pub(crate) fn prompt(&self) -> &'static str {
        use crate::tui::state::SearchDirection;
        match self.direction {
            SearchDirection::Forward => "/",
            SearchDirection::Backward => "?",
        }
    }

    /// Ctrl+C clears the input through `InputLine`; Ctrl+D closes it once it is empty.
    pub(crate) fn handle_key(&mut self, input_event: &InputEvent) -> BarKey {
        let Some(input) = self.input.as_mut() else {
            return BarKey::Closed;
        };
        match input_event {
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Enter),
            }) => BarKey::Commit,
            InputEvent::Keyboard(KeyPress::Plain {
                key: Key::SpecialKey(SpecialKey::Esc),
            }) => {
                self.input = None;
                BarKey::Closed
            }
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character('d'),
                mask,
            }) if *mask == ModifierKeysMask::new().with_ctrl() && input.text().is_empty() => {
                self.input = None;
                BarKey::Closed
            }
            _ => {
                input.handle_key(input_event);
                BarKey::Edited
            }
        }
    }

    /// An empty pattern clears the search and a bad one keeps it; answers a new search's direction.
    pub(crate) fn commit(&mut self) -> Option<crate::tui::state::SearchDirection> {
        let pattern = self.input.take()?.text().to_string();
        if pattern.is_empty() {
            self.search = None;
            self.error = None;
            return None;
        }
        match regex::Regex::new(&pattern) {
            Ok(regex) => {
                self.search = Some(crate::tui::state::TextSearch {
                    pattern,
                    regex,
                    direction: self.direction,
                    current: None,
                });
                self.error = None;
                Some(self.direction)
            }
            Err(error) => {
                self.error = Some(crate::tui::notice::Notice::new(format!(
                    "bad regex: {error}"
                )));
                None
            }
        }
    }
}

/// The background and foreground of a search match, and of the one `n` and `N` sit on.
pub(crate) fn match_colors(
    theme: &crate::tui::theme::HelixTheme,
    current: bool,
) -> (crate::tui::theme::Color, crate::tui::theme::Color) {
    let bg = if current {
        theme.ui.selection
    } else {
        theme.ui.matched
    };
    (
        bg,
        crate::tui::widgets::contrast::ensure_readable_fg(theme.ui.text, bg),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(bar: &mut SearchBar, text: &str) {
        for ch in text.chars() {
            bar.handle_key(&crate::tui::test_support::key(Key::Character(ch)));
        }
    }

    #[test]
    fn esc_closes_the_input_and_keeps_the_committed_search() {
        use crate::tui::state::SearchDirection;
        let mut bar = SearchBar::default();
        bar.open(SearchDirection::Forward);
        typed(&mut bar, "ab");
        assert_eq!(bar.commit(), Some(SearchDirection::Forward));
        bar.open(SearchDirection::Backward);
        assert_eq!(bar.prompt(), "?");
        typed(&mut bar, "c");
        let esc = crate::tui::test_support::key(Key::SpecialKey(SpecialKey::Esc));
        assert_eq!(bar.handle_key(&esc), BarKey::Closed);
        assert!(!bar.is_open());
        assert_eq!(bar.search.as_ref().map(|s| s.pattern.as_str()), Some("ab"));
    }

    #[test]
    fn ctrl_d_closes_only_an_empty_input() {
        use crate::tui::state::SearchDirection;
        let mut bar = SearchBar::default();
        bar.open(SearchDirection::Forward);
        typed(&mut bar, "a");
        let ctrl = |ch| {
            InputEvent::Keyboard(KeyPress::WithModifiers {
                key: Key::Character(ch),
                mask: ModifierKeysMask::new().with_ctrl(),
            })
        };
        assert_eq!(bar.handle_key(&ctrl('d')), BarKey::Edited);
        assert!(bar.is_open());
        assert_eq!(bar.handle_key(&ctrl('c')), BarKey::Edited);
        assert_eq!(bar.input.as_ref().map(|input| input.text()), Some(""));
        assert_eq!(bar.handle_key(&ctrl('d')), BarKey::Closed);
        assert!(!bar.is_open());
    }

    #[test]
    fn a_bad_regex_keeps_the_search_and_an_empty_one_clears_it() {
        use crate::tui::state::SearchDirection;
        let mut bar = SearchBar::default();
        bar.open(SearchDirection::Forward);
        typed(&mut bar, "a");
        bar.commit();
        bar.open(SearchDirection::Forward);
        bar.input = Some(crate::tui::widgets::input_line::InputLine::with_text(
            "(".to_string(),
        ));
        assert_eq!(bar.commit(), None);
        assert!(bar.error.is_some());
        assert_eq!(bar.search.as_ref().map(|s| s.pattern.as_str()), Some("a"));
        bar.open(SearchDirection::Forward);
        bar.input = Some(crate::tui::widgets::input_line::InputLine::new());
        assert_eq!(bar.commit(), None);
        assert!(bar.is_empty());
    }
}
