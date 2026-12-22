//! Which prompts of the running turn its provider holds without taking them
//! up, read from the [`AGENT_PROMPT_STATE_EVIDENCE_KIND_V1`] rows a runtime
//! records.
//!
//! The desktop chat and `dure transcript` read the same rule from the page
//! they show (`waitingPrompts` in `cli/lib/contracts/agent-prompt-take-up.mjs`).
//! Both copies are held to `testdata/waiting-prompts-v1.json`, so a reader on
//! either side shows the same messages as held.

use std::collections::{BTreeSet, HashMap};

use serde::Deserialize;
use serde_json::Value;

use super::{
    AGENT_PROMPT_STATE_EVIDENCE_KIND_V1, AgentClientMessageIdV1, AgentPromptStateV1,
    AgentTimelineActiveTurnV1, AgentTimelineItemBodyV1, AgentTimelineRowV1,
};

/// The prompts of the running turn, its own and each steer, that reached the
/// provider but that it has not taken up yet, by client message id: the
/// newest prompt-state row on each says [`AgentPromptStateV1::Waiting`]. A
/// steer, the person's message or Dure's notice, counts when its row is
/// among `rows`; the turn's own prompt counts even when its row is above
/// them. A prompt whose turn ended waits for nothing.
///
/// `rows` must end at the timeline's newest row, as a tail read does. An
/// older window can hold a prompt's wait without the row that ended it.
#[must_use]
pub fn waiting_prompts(
    rows: &[AgentTimelineRowV1],
    active_turn: Option<&AgentTimelineActiveTurnV1>,
) -> BTreeSet<AgentClientMessageIdV1> {
    let Some(turn) = active_turn else {
        return BTreeSet::new();
    };
    let mut prompts = BTreeSet::from([&turn.client_message_id]);
    let mut states = HashMap::new();
    for row in rows {
        let item = &row.item;
        let Some(id) = &item.client_message_id else {
            continue;
        };
        match &item.body {
            body if body.is_turn_input() && item.turn_id.as_ref() == Some(&turn.turn_id) => {
                prompts.insert(id);
            }
            AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
                if kind == AGENT_PROMPT_STATE_EVIDENCE_KIND_V1 =>
            {
                states.insert(id, prompt_state(value));
            }
            _ => {}
        }
    }
    prompts
        .into_iter()
        .filter(|id| states.get(id) == Some(&Some(AgentPromptStateV1::Waiting)))
        .cloned()
        .collect()
}

/// The state a prompt-state row's value (`{"state": ...}`) names, if any.
pub fn parse_prompt_state(value: &Value) -> Option<AgentPromptStateV1> {
    value
        .get("state")
        .and_then(|state| AgentPromptStateV1::deserialize(state).ok())
}

fn prompt_state(value: &Value) -> Option<AgentPromptStateV1> {
    parse_prompt_state(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table, read past its `about` line.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        schema_version: u32,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        case: String,
        active_turn: Option<AgentTimelineActiveTurnV1>,
        rows: Vec<AgentTimelineRowV1>,
        waiting: Vec<String>,
    }

    #[test]
    fn waiting_prompts_follow_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/waiting-prompts-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            let waiting: Vec<String> = waiting_prompts(&case.rows, case.active_turn.as_ref())
                .iter()
                .map(ToString::to_string)
                .collect();
            assert_eq!(waiting, case.waiting, "{}", case.case);
        }
    }
}
