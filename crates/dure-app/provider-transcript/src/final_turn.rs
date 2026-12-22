//! The newest completed turn and the inputs it received, using the
//! provider's final markers. Hidden provider input still separates turns;
//! the visible transcript's last user entry is not a turn boundary.
use serde_json::Value;

use crate::{
    ConversationTurnRole, InboxWake, Limits, TranscriptRoots, TurnParser, conversation_path,
    provider_parsers, read_window,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InputOrigin {
    InboxWake(InboxWake),
    /// The input carries Dure's send header; it is no proof of an author.
    AgentMessage,
    Provider,
    /// No marker says who supplied this text.
    Unattributed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FinalTurn {
    /// The provider's turn ID, or the native prompt record's own UUID.
    pub key: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub inputs: Vec<InputOrigin>,
    pub inputs_complete: bool,
    /// Exact first prompt, only when this read proves the conversation's first turn.
    pub initial_prompt: Option<String>,
    pub response: Option<String>,
}

/// The completed turn in the same bounded, branch-aware read used for the
/// transcript. The answer stays tied to that completed turn even when the
/// provider has already started another one.
pub fn read(
    roots: &TranscriptRoots,
    provider: &str,
    conversation: &str,
) -> Result<Option<FinalTurn>, String> {
    let (parse, _) = provider_parsers(provider)?;
    let path = conversation_path(roots, provider, conversation)?;
    read_window(
        &path,
        provider,
        conversation,
        parse,
        None,
        Limits::DEFAULT,
        None,
        0,
    )
    .map(|window| window.final_turn)
}

#[derive(Default)]
pub(crate) struct Collector {
    turn_key: Option<String>,
    inputs: Vec<InputOrigin>,
    started_at: Option<String>,
    completed: Option<FinalTurn>,
    last_finished: Option<FinalTurn>,
    inputs_complete: bool,
    after_completion: bool,
    first_turn: bool,
    initial_prompt: Option<String>,
    saw_input: bool,
}

impl Collector {
    pub(crate) fn new(from_start: bool) -> Self {
        Self {
            inputs_complete: from_start,
            first_turn: from_start,
            ..Self::default()
        }
    }

    pub(crate) fn unread_record(&mut self) {
        self.inputs_complete = false;
        self.after_completion = false;
        self.completed = None;
        self.turn_key = None;
        self.inputs.clear();
        self.started_at = None;
        self.first_turn = false;
        self.initial_prompt = None;
    }

    pub(crate) fn record(
        &mut self,
        provider: &str,
        value: &Value,
        _offset: u64,
        parse: TurnParser,
    ) {
        let parsed = parse(value);
        let payload = value.get("payload").unwrap_or(value);
        let started = payload.get("type").and_then(Value::as_str) == Some("task_started");
        let input = match parsed.as_ref() {
            Some((ConversationTurnRole::User, text)) => Some(input_origin(text)),
            // Even input the visible transcript leaves out separates turns.
            _ if (value.get("type").and_then(Value::as_str) == Some("user")
                && value
                    .pointer("/message/content")
                    .and_then(crate::text_content)
                    .is_some())
                || value.pointer("/attachment/type").and_then(Value::as_str)
                    == Some("queued_command")
                || crate::codex_user_text(value).is_some()
                || (provider == "antigravity"
                    && crate::antigravity::antigravity_hidden_input(value)) =>
            {
                Some(InputOrigin::Provider)
            }
            _ => None,
        };
        if started || (input.is_some() && self.after_completion) {
            if self.turn_key.is_some() || self.after_completion || self.saw_input {
                self.first_turn = false;
                self.initial_prompt = None;
            }
            self.inputs.clear();
            self.started_at = timestamp(value);
            self.turn_key = None;
            self.completed = None;
            self.inputs_complete = true;
            self.after_completion = false;
        }
        if self.turn_key.is_none() {
            self.turn_key = payload
                .get("turn_id")
                .or_else(|| value.get("prompt_id"))
                .or_else(|| {
                    (input.is_some() && value.get("type").and_then(Value::as_str) == Some("user"))
                        .then(|| value.get("uuid"))
                        .flatten()
                })
                .or_else(|| {
                    (provider == "pi" && input.is_some())
                        .then(|| value.get("id"))
                        .flatten()
                })
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .or_else(|| {
                    (provider == "antigravity" && input.is_some())
                        .then(|| value.get("step_index").and_then(Value::as_u64))
                        .flatten()
                        .map(|index| format!("step-{index}"))
                });
        }
        if let Some(input) = input {
            if self.first_turn
                && !self.saw_input
                && let Some((ConversationTurnRole::User, text)) = parsed.as_ref()
                && text.len() <= 16 * 1024
            {
                self.initial_prompt = Some(text.clone());
            }
            self.saw_input = true;
            if self.started_at.is_none() {
                self.started_at = timestamp(value);
            }
            // Bound metadata as well as the transcript itself. Missing
            // context stays unattributed rather than granting provenance.
            if self.inputs.len() < 255 {
                self.inputs.push(input);
            } else if self.inputs.len() == 255 {
                self.inputs.push(InputOrigin::Provider);
                self.inputs_complete = false;
            }
        }
        if ended(provider, value) {
            self.after_completion = true;
            // A provider can record both a final message and its turn's
            // completion. They describe one turn with the same inputs.
            let Some(key) = self.turn_key.clone() else {
                self.last_finished = None;
                return;
            };
            self.completed = Some(FinalTurn {
                key,
                started_at: self.started_at.clone(),
                finished_at: timestamp(value),
                inputs: self.inputs.clone(),
                inputs_complete: self.inputs_complete,
                initial_prompt: self.initial_prompt.clone(),
                response: provider_final_response(provider, value)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| {
                        self.completed
                            .as_ref()
                            .and_then(|turn| turn.response.clone())
                    }),
            });
            self.last_finished = self.completed.clone();
        }
    }

    pub(crate) fn finish(self) -> Option<FinalTurn> {
        self.last_finished
    }
}

#[must_use]
pub fn input_origin(text: &str) -> InputOrigin {
    if let Some(wake) = InboxWake::read(text) {
        InputOrigin::InboxWake(wake)
    } else if text.starts_with("[dure send · ") {
        InputOrigin::AgentMessage
    } else {
        InputOrigin::Unattributed
    }
}

fn timestamp(value: &Value) -> Option<String> {
    value
        .get("timestamp")
        .or_else(|| value.get("created_at"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn ended(provider: &str, value: &Value) -> bool {
    match provider {
        "claude" => {
            value
                .pointer("/message/stop_reason")
                .and_then(Value::as_str)
                == Some("end_turn")
        }
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            payload.get("type").and_then(Value::as_str) == Some("task_complete")
                || payload.get("phase").and_then(Value::as_str) == Some("final_answer")
        }
        "pi" => crate::pi::pi_final_reply(value),
        "antigravity" => crate::antigravity::antigravity_final_reply(value),
        _ => false,
    }
}

/// Preserve explicit final markers; a tool preamble is not a final response.
pub fn provider_final_response(provider: &str, value: &Value) -> Option<String> {
    match provider {
        "claude"
            if value
                .pointer("/message/stop_reason")
                .and_then(Value::as_str)
                == Some("end_turn") =>
        {
            crate::claude_turn(value)
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        "codex" => {
            let payload = value.get("payload").unwrap_or(value);
            if payload.get("type").and_then(Value::as_str) == Some("task_complete") {
                return payload
                    .get("last_agent_message")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
            }
            (payload.get("phase").and_then(Value::as_str) == Some("final_answer"))
                .then(|| crate::codex_turn(value))
                .flatten()
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        "pi" if crate::pi::pi_final_reply(value) => crate::pi_turn(value)
            .filter(|(role, _)| *role == ConversationTurnRole::Agent)
            .map(|(_, text)| text),
        "antigravity" if crate::antigravity::antigravity_final_reply(value) => {
            crate::antigravity_turn(value)
                .filter(|(role, _)| *role == ConversationTurnRole::Agent)
                .map(|(_, text)| text)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn collect(records: Vec<Value>) -> Option<FinalTurn> {
        let mut collector = Collector::new(true);
        for (index, value) in records.iter().enumerate() {
            collector.record("claude", value, index as u64, crate::claude_turn);
        }
        collector.finish()
    }

    fn input(text: &str) -> Value {
        json!({"type":"user", "uuid":format!("prompt-{text}"), "timestamp":"2026-12-21T01:00:00Z", "message":{"content":text}})
    }

    fn done(id: &str, text: &str) -> Value {
        json!({"type":"assistant", "uuid":id, "timestamp":"2026-12-21T01:00:05Z", "message":{"content":text,"stop_reason":"end_turn"}})
    }

    #[test]
    fn only_the_first_turn_carries_the_initial_prompt() {
        let first = collect(vec![input("A first note"), done("first", "The answer")]).unwrap();
        assert_eq!(first.initial_prompt.as_deref(), Some("A first note"));
        let repeated = collect(vec![
            input("A first note"),
            done("first", "The answer"),
            input("A first note"),
            done("later", "Another answer"),
        ])
        .unwrap();
        assert_eq!(repeated.initial_prompt, None);
    }

    #[test]
    fn a_partial_window_needs_a_turn_boundary_before_its_inputs_are_complete() {
        let mut collector = Collector::new(false);
        collector.record(
            "claude",
            &input("steered into an earlier turn"),
            90,
            crate::claude_turn,
        );
        collector.record(
            "claude",
            &done("partial", "Partial context"),
            100,
            crate::claude_turn,
        );
        assert!(!collector.last_finished.as_ref().unwrap().inputs_complete);
        collector.record("claude", &input("a new turn"), 110, crate::claude_turn);
        collector.record(
            "claude",
            &done("complete", "Complete context"),
            120,
            crate::claude_turn,
        );
        assert!(collector.finish().unwrap().inputs_complete);
    }

    #[test]
    fn a_background_turn_never_inherits_the_previous_persons_input() {
        let wake = InboxWake::for_message("abcdef012345");
        let mut background = input("A scheduled task woke up");
        background["isMeta"] = json!(true);
        let turn = collect(vec![
            input(&wake),
            done("person-answer", "The answer"),
            background,
            done("background", "Task done"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-A scheduled task woke up");
        assert_eq!(turn.inputs, [InputOrigin::Provider]);
    }

    #[test]
    fn a_steered_wake_belongs_to_the_turn_that_read_it() {
        let wake = InboxWake::for_message("abcdef012345");
        let steer = json!({"type":"attachment", "attachment": {
            "type":"queued_command", "commandMode":"prompt", "origin":{"kind":"human"}, "prompt":wake,
        }});
        let turn = collect(vec![
            input("Keep working"),
            steer,
            done("steered", "Here is the answer"),
        ])
        .unwrap();
        assert_eq!(turn.inputs.len(), 2);
        assert!(
            matches!(&turn.inputs[1], InputOrigin::InboxWake(wake) if wake.reference == "abcdef012345")
        );
    }

    #[test]
    fn a_turn_without_words_never_reuses_the_previous_answer() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
            done("two", ""),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-Next");
        assert_eq!(turn.response, None);
    }

    #[test]
    fn a_finished_turn_keeps_its_own_inputs_after_the_next_turn_starts() {
        let turn = collect(vec![
            input("First"),
            done("one", "Old answer"),
            input("Next"),
        ])
        .unwrap();
        assert_eq!(turn.key, "prompt-First");
        assert_eq!(turn.response.as_deref(), Some("Old answer"));
    }
}
