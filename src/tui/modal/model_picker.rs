#[allow(clippy::wildcard_imports)] // r3bl is Explorer's shared vocabulary: see AGENTS.md
use r3bl_tui::*;

/// Cool to hot, so the level reads at a glance.
pub fn tag(
    effort: crate::model_spec::Effort,
) -> Option<crate::tui::widgets::input_box::Tag<'static>> {
    use crate::model_spec::Effort;
    use crate::tui::theme::Color;
    use crate::tui::widgets::input_box::Tag;
    let color = match effort {
        Effort::Default => return None,
        Effort::Low => Color::from_u8(0x2a, 0x9d, 0x8f),
        Effort::Medium => Color::from_u8(0x3a, 0x9a, 0x4a),
        Effort::High => Color::from_u8(0xd4, 0xa0, 0x17),
        Effort::XHigh => Color::from_u8(0xe0, 0x70, 0x20),
        Effort::Max => Color::from_u8(0xc8, 0x32, 0x32),
    };
    Some(Tag {
        text: effort.as_str(),
        color,
    })
}

/// Opens the model picker for `purpose`, preselecting the model in use, and retries the model
/// lists that failed to load.
pub fn open(
    state: &mut crate::tui::state::AppState,
    main_tx: crate::signal::MainTx,
    purpose: crate::tui::modal::model_picker::ModelPickerPurpose,
) {
    use crate::tui::modal::Modal;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    // The model of a window whose turn is running is settled for the whole turn: the turn
    // runs on it already, and its node records it. Once the turn is over, the reasoning on
    // disk resumes on whatever is picked here.
    if let ModelPickerPurpose::Window(id) = &purpose
        && crate::tui::panes::discussion::launch::window_is_running(state, *id)
    {
        if let Some(discussion) = state.discussions.get_mut(id) {
            discussion.notice =
                Some("this turn is running: its model is fixed until it ends".to_string());
        }
        return;
    }
    for endpoint in &state.agent.endpoints {
        if matches!(state.models.lists.get(&endpoint.name), Some(Err(_))) {
            fetch_models(endpoint, main_tx.clone());
        }
    }
    state.model_picker.query.clear();
    state.model_picker.results = run_model_match("", state);
    state.model_picker.scroll_offset = 0;
    let current = match &purpose {
        ModelPickerPurpose::Window(id) => state
            .discussions
            .get(id)
            .and_then(|discussion| discussion.model.clone()),
        ModelPickerPurpose::Duplicate(node) => state
            .conversations
            .read()
            .node(node)
            .and_then(|node| node.meta.model_spec()),
    };
    state.model_picker_effort = current.as_ref().map(|spec| spec.effort).unwrap_or_default();
    state.model_picker.selected = current.and_then(|current| {
        state
            .models
            .specs
            .iter()
            .position(|spec| spec.endpoint == current.endpoint && spec.model == current.model)
    });
    Modal::open(state, Modal::ModelPicker(purpose));
}

/// Hands `input_event` to the model picker, the modal in front.
pub fn handle(
    state: &mut crate::tui::state::AppState,
    input_event: &InputEvent,
    purpose: crate::tui::modal::model_picker::ModelPickerPurpose,
    main_tx: crate::signal::MainTx,
) {
    use crate::tui::modal::Modal;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    match input_event {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Esc),
        }) => {
            Modal::close(state);
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Enter),
        }) => {
            let picked = state
                .model_picker
                .selected
                .or_else(|| state.model_picker.results.first().copied())
                .and_then(|index| state.models.specs.get(index).cloned());
            let Some(mut spec) = picked else {
                return;
            };
            spec.effort = state.model_picker_effort;
            Modal::close(state);
            match purpose {
                ModelPickerPurpose::Window(id) => {
                    if let Some(discussion) = state.discussions.get_mut(&id) {
                        discussion.model = Some(spec.clone());
                        discussion.notice = None;
                    }
                    state.last_picked_model = Some(spec);
                }
                ModelPickerPurpose::Duplicate(node) => {
                    crate::tui::panes::discussion::window::duplicate(state, main_tx, &node, spec);
                }
            }
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::Tab),
        }) => {
            state.model_picker_effort = state.model_picker_effort.next();
            return;
        }
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(SpecialKey::BackTab),
        }) => {
            state.model_picker_effort = state.model_picker_effort.prev();
            return;
        }
        _ => {}
    }

    if state.model_picker.query.handle_key(input_event) {
        let query = state.model_picker.query.text().to_string();
        state.model_picker.results = run_model_match(&query, state);
        state.model_picker.selected = state.model_picker.results.first().copied();
        state.model_picker.scroll_offset = 0;
        return;
    }
    if !crate::tui::modal::list::wheel_outside(state, input_event) {
        let page = crate::tui::modal::list::page_size(state);
        state.model_picker.navigate(input_event, page);
    }
}

/// Gets the model list of `endpoint` in the background: fetched from an OpenAI-compatible
/// server, taken from the configuration for the `claude` CLI.
pub fn fetch_models(endpoint: &crate::endpoint::Endpoint, main_tx: crate::signal::MainTx) {
    use crate::endpoint::EndpointKind;
    use crate::signal::AppSignal;
    let name = endpoint.name.clone();
    let kind = endpoint.kind.clone();
    tokio::spawn(async move {
        let result = match kind {
            EndpointKind::Http {
                url,
                token,
                provider,
            } => crate::agent::models::fetch(&url, &token, provider).await,
            EndpointKind::ClaudeCode { models } => Ok(models),
        };
        crate::signal::send(
            &main_tx,
            AppSignal::ModelsFetched {
                endpoint: name,
                result,
            },
        );
    });
}

/// The specs matching `text`, best match first; an empty query lists them all.
pub fn run_model_match(text: &str, state: &crate::tui::state::AppState) -> Vec<usize> {
    use crate::util::fuzzy::Kind;
    let specs = &state.models.specs;
    crate::util::fuzzy::ranked(
        Kind::Plain,
        text,
        specs
            .iter()
            .enumerate()
            .map(|(index, spec)| (index, spec.short_label())),
    )
    .unwrap_or_else(|| (0..specs.len()).collect())
}

/// Paints the model picker's list.
pub fn render(
    state: &mut crate::tui::state::AppState,
    painter: &mut crate::tui::widgets::fuzzy_picker::FuzzyPicker,
    list: &crate::tui::modal::ModalBox,
) -> RenderOpIRVec {
    use crate::tui::widgets::fuzzy_picker::{PickerColors, PickerRow};
    let view = crate::tui::modal::list::visible(&mut state.model_picker, list.rows);
    let mut rows: Vec<PickerRow> = state.model_picker.results[view.range]
        .iter()
        .map(|index| {
            PickerRow::plain(
                state
                    .models
                    .specs
                    .get(*index)
                    .map(crate::model_spec::ModelSpec::short_label)
                    .unwrap_or_default(),
            )
        })
        .collect();
    // A picker with nothing to offer says why: an endpoint whose list failed, or none at
    // all, is the reason there is no model to choose.
    if state.model_picker.results.is_empty() {
        let errors = state.models.errors();
        let text = if !errors.is_empty() {
            errors.join("  ")
        } else if state.agent.endpoints.is_empty() {
            "No endpoint: declare one in config.kdl and its token in auth.kdl".to_string()
        } else {
            "No model: none of the endpoints reported one".to_string()
        };
        rows.push(PickerRow::accented(text, state.theme.ui.error));
    }
    // The explanation is no result, so it never wears the selection bar.
    let selected = if state.model_picker.results.is_empty() {
        None
    } else {
        Some(view.selected)
    };
    crate::tui::modal::list::paint_rows(
        PickerColors::in_overlay(&state.theme),
        painter,
        state.model_picker.query.text(),
        &rows,
        selected,
        list,
    )
}

/// What a pick in the Model Picker applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelPickerPurpose {
    /// The next prompt of a Discussion window.
    Window(usize),
    /// A new sibling of this node, running the same prompt with the picked model.
    Duplicate(crate::conversation::NodeId),
}

/// Models offered by the Model Picker.
#[derive(Clone, Default)]
pub struct ModelCatalog {
    /// Result of the last `/models` fetch of each endpoint, by endpoint name.
    pub lists: std::collections::HashMap<String, Result<Vec<String>, String>>,
    /// Every `endpoint × model`, in display order. No effort is listed: the picker's tag
    /// chooses it.
    pub specs: Vec<crate::model_spec::ModelSpec>,
}

impl ModelCatalog {
    pub fn set_list(
        &mut self,
        agent: &crate::agent::AgentConfig,
        endpoint: &str,
        result: Result<Vec<String>, String>,
    ) {
        use crate::model_spec::ModelSpec;
        self.lists.insert(endpoint.to_string(), result);
        self.specs.clear();
        for endpoint in &agent.endpoints {
            let Some(Ok(models)) = self.lists.get(&endpoint.name) else {
                continue;
            };
            for model in models {
                self.specs.push(ModelSpec::bare(&endpoint.name, model));
            }
        }
    }

    /// The fetch failures, as `endpoint: reason`.
    pub fn errors(&self) -> Vec<String> {
        let mut errors: Vec<String> = self
            .lists
            .iter()
            .filter_map(|(name, result)| result.as_ref().err().map(|e| format!("{name}: {e}")))
            .collect();
        errors.sort();
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_spec::Effort;
    use crate::model_spec::ModelSpec;
    use crate::tui::modal::model_picker::ModelPickerPurpose;
    use crate::tui::state::AppState;

    fn state_with_models() -> AppState {
        use crate::agent::AgentConfig;
        use crate::endpoint::Endpoint;
        use crate::endpoint::EndpointKind;
        use crate::tui::panes::discussion::state::DiscussionState;
        let mut state = AppState::blank_for_test();
        let models = vec!["opus".to_string(), "sonnet".to_string()];
        state.agent = std::sync::Arc::new(AgentConfig {
            endpoints: vec![Endpoint {
                name: "claude".to_string(),
                kind: EndpointKind::ClaudeCode {
                    models: models.clone(),
                },
            }],
            ..Default::default()
        });
        let agent = std::sync::Arc::clone(&state.agent);
        state.models.set_list(&agent, "claude", Ok(models));
        state.discussions.insert(
            1,
            DiscussionState {
                model: ModelSpec::parse("claude/sonnet/high"),
                ..Default::default()
            },
        );
        state
    }

    fn key(special: SpecialKey) -> InputEvent {
        InputEvent::Keyboard(KeyPress::Plain {
            key: Key::SpecialKey(special),
        })
    }

    fn send(state: &mut AppState, event: InputEvent) {
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        handle(state, &event, ModelPickerPurpose::Window(1), main_tx);
    }

    fn open_on_window(state: &mut AppState) {
        let (main_tx, _rx) = tokio::sync::mpsc::channel(1);
        open(state, main_tx, ModelPickerPurpose::Window(1));
    }

    #[test]
    fn the_catalog_lists_each_model_once() {
        let state = state_with_models();
        let labels: Vec<String> = state
            .models
            .specs
            .iter()
            .map(ModelSpec::short_label)
            .collect();
        assert_eq!(labels, ["claude/opus", "claude/sonnet"]);
    }

    #[test]
    fn the_picker_opens_on_the_current_model_and_effort() {
        let mut state = state_with_models();
        open_on_window(&mut state);
        assert_eq!(state.model_picker.selected, Some(1));
        assert_eq!(state.model_picker_effort, Effort::High);
    }

    #[test]
    fn tab_and_shift_tab_cycle_the_effort() {
        let mut state = state_with_models();
        open_on_window(&mut state);
        send(&mut state, key(SpecialKey::Tab));
        assert_eq!(state.model_picker_effort, Effort::XHigh);
        send(&mut state, key(SpecialKey::Tab));
        send(&mut state, key(SpecialKey::Tab));
        assert_eq!(state.model_picker_effort, Effort::Default);
        assert_eq!(tag(state.model_picker_effort), None);
        send(&mut state, key(SpecialKey::BackTab));
        assert_eq!(state.model_picker_effort, Effort::Max);
        assert_eq!(state.model_picker.query.text(), "");
    }

    #[test]
    fn enter_picks_the_selected_model_with_the_tag_effort() {
        let mut state = state_with_models();
        open_on_window(&mut state);
        send(&mut state, key(SpecialKey::BackTab));
        send(&mut state, key(SpecialKey::Enter));
        assert!(state.modal.is_none());
        assert_eq!(
            state.discussions[&1].model,
            ModelSpec::parse("claude/sonnet/medium")
        );
    }
}
