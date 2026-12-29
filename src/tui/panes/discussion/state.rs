//! A Discussion window's state, the prompts queued behind running turns, and the
//! highlights saved per node.

use std::fmt::Debug;

/// State of one Discussion window.
#[derive(Clone, Default)]
pub struct DiscussionState {
    /// Node shown; `None` for a new conversation whose first prompt is not sent yet.
    pub node: Option<crate::conversation::NodeId>,
    /// Item this unsent conversation investigates: the node its first send creates is
    /// linked to it, whatever the prompt was edited into.
    pub investigates: Option<crate::todo::TodoId>,
    pub prompt: String,
    pub reply: String,
    /// Work log of the node's turn: narration and tool calls, never part of the reply.
    pub work_log: Vec<String>,
    /// First work log entry of the current round; 0 again once the next render sees no running turn.
    pub log_start: usize,
    /// Thinking of the running turn, streamed dimmed; empty once the turn is over.
    pub thinking: String,
    /// Revision of the running turn's live texts the fields above were copied from; `None`
    /// when they have to be taken again, as after the texts were replaced from disk.
    pub live_revision: Option<u64>,
    /// Bumped whenever the texts are replaced as a whole (content read from disk, a
    /// prompt sent, a turn finished), which no length tells apart.
    pub content_revision: u64,
    /// False until the node's prompt and reply have been read from disk.
    pub loaded: bool,
    /// The next prompt, as typed so far.
    pub draft: crate::tui::widgets::input_line::InputLine,
    /// Model the next prompt is sent to.
    pub model: Option<crate::model_spec::ModelSpec>,
    /// Why the last send was refused; cleared by the next edit.
    pub notice: Option<String>,
    /// The document laid out from the texts above, kept with the window rather than the
    /// pane slot, so a window moved to another slot is not laid out again.
    pub(crate) doc_cache: crate::tui::panes::discussion::document::DocCache,
}

/// A prompt waiting to start: for the running turns to end, or — while the quota of its
/// model is used up — until `hold_until`. Its text is not copied: it stays the draft of
/// `window`, editable until the turn starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingTurn {
    pub window: usize,
    /// Node the window showed when the prompt was queued.
    pub parent: Option<crate::conversation::NodeId>,
    /// When its quota hold lifts, epoch seconds; `None` when no quota holds it.
    pub hold_until: Option<i64>,
}

/// Highlighted byte ranges (start inclusive, end exclusive) in the prompt and the reply
/// of one node.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeHighlights {
    #[serde(default)]
    pub prompt: Vec<(usize, usize)>,
    #[serde(default)]
    pub reply: Vec<(usize, usize)>,
}

impl DiscussionState {
    /// The work log entries on screen; layout, selection and status line all read them.
    pub fn shown_work_log(&self) -> &[String] {
        &self.work_log[self.shown_log_start()..]
    }

    /// The first work log entry on screen: those of the rounds kept.
    pub fn shown_log_start(&self) -> usize {
        self.log_start.min(self.work_log.len())
    }

    /// Takes what the running turn has produced since the last frame. The texts only
    /// grow over a turn and its work-log entries are never rewritten, so the copy
    /// appends what is new instead of taking the whole texts again; a text that shrank
    /// or was rewritten is taken whole, which the layout cache has to know.
    pub fn mirror(&mut self, live: &crate::agent::turn::live::LiveTurn) {
        if self.live_revision == Some(live.revision()) {
            return;
        }
        let reply_replaced = append_str(&mut self.reply, &live.reply);
        let thinking_replaced = append_str(&mut self.thinking, &live.thinking);
        let work_log_replaced = if live.work_log.len() >= self.work_log.len()
            && live.work_log.starts_with(&self.work_log)
        {
            self.work_log
                .extend_from_slice(&live.work_log[self.work_log.len()..]);
            false
        } else {
            self.work_log.clone_from(&live.work_log);
            true
        };
        if reply_replaced || thinking_replaced || work_log_replaced {
            self.content_revision += 1;
        }
        if self.prompt != live.prompt {
            self.prompt.clone_from(&live.prompt);
        }
        self.log_start = live.log_start();
        self.live_revision = Some(live.revision());
    }

    /// Shows the node's texts read from disk; a running turn's live texts are retaken next frame.
    pub fn show_content(&mut self, prompt: String, reply: String, work_log: Vec<String>) {
        self.prompt = prompt;
        self.reply = reply;
        self.work_log = work_log;
        self.thinking.clear();
        self.log_start = 0;
        self.live_revision = None;
        self.content_revision += 1;
    }

    /// The texts a finished turn left, which the window still showed live.
    pub fn show_finished_turn(&mut self, reply: &str, work_log: &[String]) {
        self.reply.clear();
        self.reply.push_str(reply);
        self.work_log.clear();
        self.work_log.extend_from_slice(work_log);
        self.content_revision += 1;
    }
}

/// `text` takes `live` as a whole: what is new is appended, and a text that is not an
/// extension of it — a reply rewritten, a node swapped under the window — is copied and
/// reports `true`, since only a revision tells the layout cache such a change apart.
fn append_str(text: &mut String, live: &str) -> bool {
    if live.len() >= text.len() && live.starts_with(text.as_str()) {
        text.push_str(&live[text.len()..]);
        false
    } else {
        text.clear();
        text.push_str(live);
        true
    }
}

impl NodeHighlights {
    pub fn part(&self, part: crate::tui::selection::DocPart) -> &[(usize, usize)] {
        use crate::tui::selection::DocPart;
        match part {
            DocPart::Prompt => &self.prompt,
            DocPart::Reply => &self.reply,
            DocPart::WorkLog | DocPart::Thinking => &[],
        }
    }

    /// The ranges of `part`; the work log and thinking have none, highlights cover the prompt and reply.
    pub fn part_mut(
        &mut self,
        part: crate::tui::selection::DocPart,
    ) -> Option<&mut Vec<(usize, usize)>> {
        use crate::tui::selection::DocPart;
        match part {
            DocPart::Prompt => Some(&mut self.prompt),
            DocPart::Reply => Some(&mut self.reply),
            DocPart::WorkLog | DocPart::Thinking => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prompt.is_empty() && self.reply.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_takes_what_the_turn_produced_since_the_last_frame() {
        use crate::agent::turn::live::LiveTurn;
        let mut discussion = DiscussionState {
            reply: "one".to_string(),
            work_log: vec!["a".to_string()],
            ..DiscussionState::default()
        };
        let live = LiveTurn::for_test("one two", &["a", "b"], "thinking", "do it");

        discussion.mirror(&live);
        assert_eq!(discussion.reply, "one two");
        assert_eq!(discussion.work_log, ["a", "b"]);
        assert_eq!(discussion.thinking, "thinking");
        assert_eq!(discussion.prompt, "do it");
        assert_eq!(discussion.live_revision, Some(live.revision()));

        // A frame with nothing new copies nothing and leaves the texts as they are.
        let revision = discussion.content_revision;
        discussion.mirror(&live);
        assert_eq!(discussion.content_revision, revision);
        assert_eq!(discussion.reply, "one two");
    }

    #[test]
    fn texts_replaced_as_a_whole_are_taken_whole() {
        use crate::agent::turn::live::LiveTurn;
        let mut discussion = DiscussionState {
            reply: "the first reply".to_string(),
            ..DiscussionState::default()
        };
        let live = LiveTurn::for_test("a different answer", &[], "", "");

        discussion.mirror(&live);
        assert_eq!(discussion.reply, "a different answer");
        assert_eq!(
            discussion.content_revision, 1,
            "the layout is laid out again"
        );
    }

    #[test]
    fn texts_replaced_from_disk_are_taken_again_from_the_running_turn() {
        use crate::agent::turn::live::LiveTurn;
        let mut discussion = DiscussionState::default();
        let live = LiveTurn::for_test("answered so far", &["a", "b"], "still thinking", "do it");
        discussion.mirror(&live);
        assert_eq!(discussion.thinking, "still thinking");

        // What `NodeContentLoaded` hands over: the reply as far as it was flushed, and
        // the work log alone, with no thinking at all.
        discussion.show_content(
            "do it".to_string(),
            "answered".to_string(),
            vec!["a".to_string(), "b".to_string()],
        );
        assert!(discussion.thinking.is_empty());
        assert_eq!(discussion.live_revision, None);

        // The same revision as the last frame, since the turn wrote nothing meanwhile,
        // and the texts it holds are the ones the window has to show again.
        discussion.mirror(&live);
        assert_eq!(discussion.reply, "answered so far");
        assert_eq!(discussion.thinking, "still thinking");
        assert_eq!(discussion.live_revision, Some(live.revision()));
    }
}
