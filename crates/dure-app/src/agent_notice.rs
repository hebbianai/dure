//! Dure's own notice in a conversation (#1795). The agent reads it as input,
//! and a person sees it as Dure's, never as their own message. Only the
//! backend writes one; a client reads it in `agent_conversation.read.v8`,
//! where a delivered notice is its own timeline row and a waiting one is
//! marked on its queued input. Readers of v7 see the same input as today:
//! a user message, and a queued input without the mark.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, ChildOutcomeV1, DomainStoreErrorV1};

/// How many parts a notice names. A lead hears from at most this many
/// children in one notice; its text counts the rest.
pub const MAX_AGENT_NOTICE_PARTS_V1: usize = 256;
const MAX_NOTICE_TOKEN_BYTES: usize = 256;

/// What a notice is about.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentNoticeKindV1 {
    /// What became of the Runs the agent started.
    ChildResults,
}

/// What one notice says, in the terms a client words itself: the client
/// writes the title from these parts in its own language, never from text a
/// child wrote.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticeV1 {
    pub kind: AgentNoticeKindV1,
    pub parts: Vec<AgentNoticePartV1>,
    /// Names what the notice holds. Withdrawing a waiting notice names the
    /// revision the person saw, so one that changed since is not withdrawn
    /// unseen.
    pub revision: String,
}

/// One child's part in a notice.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentNoticePartV1 {
    /// The child Agent, when this backend recorded it.
    pub agent_id: Option<AgentIdV1>,
    /// The name the Run was started under.
    pub name: String,
    pub outcome: ChildOutcomeV1,
}

impl AgentNoticeV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.parts.is_empty() || self.parts.len() > MAX_AGENT_NOTICE_PARTS_V1 {
            return invalid("notice.parts", "must name 1 to 256 parts");
        }
        let token = |value: &str| {
            !value.is_empty() && value.len() <= MAX_NOTICE_TOKEN_BYTES && !value.contains('\0')
        };
        if !token(&self.revision) || !self.parts.iter().all(|part| token(&part.name)) {
            return invalid("notice", "must hold bounded, nonempty names");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn notice(parts: usize) -> AgentNoticeV1 {
        AgentNoticeV1 {
            kind: AgentNoticeKindV1::ChildResults,
            parts: (0..parts)
                .map(|index| AgentNoticePartV1 {
                    agent_id: Some(AgentIdV1::new(format!("agent-{index}")).unwrap()),
                    name: format!("work-{index}"),
                    outcome: ChildOutcomeV1::TurnCompleted,
                })
                .collect(),
            revision: "3f2a".into(),
        }
    }

    #[test]
    fn a_notice_names_its_parts_on_the_wire_and_refuses_none_or_too_many() {
        let one = notice(1);
        one.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&one).unwrap(),
            json!({
                "kind": "child_results",
                "parts": [{"agentId": "agent-0", "name": "work-0", "outcome": "turn_completed"}],
                "revision": "3f2a",
            })
        );
        assert!(notice(0).validate().is_err());
        assert!(notice(MAX_AGENT_NOTICE_PARTS_V1 + 1).validate().is_err());
        let mut unnamed = notice(1);
        unnamed.parts[0].name.clear();
        assert!(unnamed.validate().is_err());
    }
}
