---
title: Panel modes, chords and closing
summary: How the two leader chords and Tab switch between Conversations and Todo, when they do nothing, and what Esc and close keep.
refs: src/tui/modal/conversation_tree/mod.rs, take_chord, switch_mode, TreeMode, TreeViewState, TodoViewState
---

`AppState::tree_mode` (`TreeMode::Conversations` or `Todo`) says which list the panel shows. Each mode keeps its own view state, `tree_view` and `todo_view`, with its filter, cursor and scroll.

`open(state, mode)` forces the mode the opening key asked for. `take_chord` handles a leader chord while the panel is up: the chord of the mode in front closes the panel; the other one switches to its list. Tab and Shift+Tab flip the mode too (`switch_mode`). Any switch does nothing while the mode in front is mid-input (`search_active`, or `todo_view.pending` set).

Esc ends what is in the way first (the `/` input, the applied filter, a todo change under way), then closes the panel. Closing keeps an applied `/` query, so the panel reopens filtered; that is why opening on a focused conversation or todo item clears it (see opening-on-focus).
