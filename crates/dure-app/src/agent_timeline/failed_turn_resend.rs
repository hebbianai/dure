//! Whether a failed turn may be sent again: only when it holds nothing but the
//! message that opened it.
//!
//! The desktop chat reads the same rule from the rows it shows
//! (`onlyItsMessage` in `src/lib/agents/chat/agentChatProjection.ts`). Both
//! are held to `testdata/failed-turn-resend-v1.json`, so the desktop and the
//! phone offer Try again on the same failures.

use super::{
    AGENT_PROVIDER_ERROR_CODE_V1, AgentTimelineItemBodyV1, AgentTimelineItemIdV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelineRowV1,
};

/// Whether `rows` show the whole turn that failed at `failure`, and it holds
/// only the person's message that opened it. Sending that message again would
/// otherwise repeat work the agent had begun, or leave out what else the turn
/// was given.
///
/// What the provider said about the failure itself is not work. Any body this
/// does not name counts as work.
#[must_use]
pub fn failed_turn_holds_only_its_message(
    rows: &[AgentTimelineRowV1],
    failure: &AgentTimelineItemIdV1,
) -> bool {
    let Some(end) = rows.iter().position(|row| &row.item.item_id == failure) else {
        return false;
    };
    let prompt = rows[end].item.client_message_id.as_ref();
    let mut message = false;
    for row in rows[..end].iter().rev() {
        match &row.item.body {
            // The store writes the start before the message. One a runtime
            // repeats after it does not open the turn.
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnStarted,
                ..
            } if message => return true,
            AgentTimelineItemBodyV1::Lifecycle {
                state:
                    AgentTimelineLifecycleStateV1::TurnCompleted
                    | AgentTimelineLifecycleStateV1::TurnFailed
                    | AgentTimelineLifecycleStateV1::TurnCanceled,
                ..
            } => return false,
            AgentTimelineItemBodyV1::Lifecycle { .. }
            | AgentTimelineItemBodyV1::QueuedInput { .. }
            | AgentTimelineItemBodyV1::ProviderEvidence { .. } => {}
            AgentTimelineItemBodyV1::Error { code, .. }
                if code == AGENT_PROVIDER_ERROR_CODE_V1
                    && prompt.is_some()
                    && row.item.client_message_id.as_ref() == prompt => {}
            AgentTimelineItemBodyV1::Message {
                role: AgentTimelineMessageRoleV1::User,
                ..
            } if !message => message = true,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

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
        rows: Vec<AgentTimelineRowV1>,
        only_its_message: bool,
    }

    #[test]
    fn a_failed_turn_holds_only_its_message_as_the_shared_vectors_say() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../../testdata/failed-turn-resend-v1.json"))
                .expect("the vectors read");
        assert_eq!(vectors.schema_version, 1);
        assert!(!vectors.cases.is_empty());
        for case in &vectors.cases {
            let failure = &case.rows.last().expect("a failure row").item.item_id;
            assert_eq!(
                failed_turn_holds_only_its_message(&case.rows, failure),
                case.only_its_message,
                "{}",
                case.case
            );
        }
    }
}
