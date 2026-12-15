//! What a Chat parent's conversation holds of one child Run's outcomes. A
//! Chat parent keeps at most one notice of its children's outcomes waiting
//! in its queue: each child in it once, with its newest outcome. This record
//! is that child's part: the outcome its parent heard last, and the one that
//! waits in the notice, with the words the notice says about it.

use serde::{Deserialize, Serialize};

use crate::{
    AgentClientMessageIdV1, AgentInteractionSessionIdV1, ChildOutcomeV1, DomainStoreErrorV1,
    MAX_AGENT_TIMELINE_TEXT_BYTES_V1, OperationIdV1,
};

pub const CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1: u16 = 1;

/// One child Run's part in its Chat parent's notices.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildResultNoticeV1 {
    pub schema_version: u16,
    /// The child Run.
    pub operation_id: OperationIdV1,
    /// The parent's conversation.
    pub interaction_session_id: AgentInteractionSessionIdV1,
    /// The newest outcome the parent heard: taken into a turn, or withdrawn
    /// from the queue by a person.
    pub heard: Option<String>,
    /// The newest finished turn the parent heard, which a wait the child's
    /// terminal raises after it does not replace.
    pub heard_turn: Option<String>,
    /// The outcome that waits in the parent's queued notice.
    pub pending: Option<ChildResultPendingNoticeV1>,
    pub updated_at_ms: i64,
}

/// A child's outcome waiting in its parent's queued notice.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChildResultPendingNoticeV1 {
    /// Distinguishes the outcome from every other one of the same Run.
    pub marker: String,
    pub outcome: ChildOutcomeV1,
    /// The notice that holds it.
    pub input_id: AgentClientMessageIdV1,
    /// The child's name, for the notice's first line.
    pub name: String,
    /// What the notice tells the parent about this outcome.
    pub markdown: String,
}

impl ChildResultNoticeV1 {
    /// The waiting outcome was heard: taken into a turn, or withdrawn.
    pub fn hear_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        if pending.outcome == ChildOutcomeV1::TurnCompleted {
            self.heard_turn = Some(pending.marker.clone());
        }
        self.heard = Some(pending.marker);
    }
}

impl ChildResultNoticeV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        let invalid = |field, reason: &str| {
            Err(DomainStoreErrorV1::InvalidRecord {
                field,
                reason: reason.into(),
            })
        };
        if self.schema_version != CHILD_RESULT_NOTICE_SCHEMA_VERSION_V1 {
            return invalid("schemaVersion", "must be 1");
        }
        if self.updated_at_ms < 0 {
            return invalid("updatedAtMs", "must be nonnegative");
        }
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        let texts = [&pending.marker, &pending.name, &pending.markdown];
        if texts
            .iter()
            .any(|text| text.is_empty() || text.contains('\0'))
            || texts.iter().map(|text| text.len()).sum::<usize>() > MAX_AGENT_TIMELINE_TEXT_BYTES_V1
        {
            return invalid("pending", "must be bounded, nonempty text");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(pending: Option<ChildResultPendingNoticeV1>) -> ChildResultNoticeV1 {
        ChildResultNoticeV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("run-1").unwrap(),
            interaction_session_id: AgentInteractionSessionIdV1::new("conversation-1").unwrap(),
            heard: Some("turn_completed:epoch:1".into()),
            heard_turn: Some("turn_completed:epoch:1".into()),
            pending,
            updated_at_ms: 5,
        }
    }

    fn pending(markdown: &str) -> ChildResultPendingNoticeV1 {
        ChildResultPendingNoticeV1 {
            marker: "input_required:epoch:1:attention-2".into(),
            outcome: ChildOutcomeV1::InputRequired,
            input_id: AgentClientMessageIdV1::new("child-results-1").unwrap(),
            name: "work-5".into(),
            markdown: markdown.into(),
        }
    }

    #[test]
    fn a_notice_round_trips_and_refuses_empty_or_oversized_text() {
        let record = notice(Some(pending(
            "Your child Run **work-5** is waiting for input.",
        )));
        record.validate().unwrap();
        let wire = serde_json::to_value(&record).unwrap();
        assert_eq!(wire["pending"]["inputId"], "child-results-1");
        assert_eq!(
            serde_json::from_value::<ChildResultNoticeV1>(wire).unwrap(),
            record
        );
        notice(None).validate().unwrap();
        assert!(notice(Some(pending(""))).validate().is_err());
        assert!(
            notice(Some(pending(
                &"x".repeat(MAX_AGENT_TIMELINE_TEXT_BYTES_V1 + 1)
            )))
            .validate()
            .is_err()
        );
        let mut future = notice(None);
        future.schema_version = 2;
        assert!(future.validate().is_err());
    }

    #[test]
    fn a_heard_outcome_is_recorded_and_a_heard_turn_kept_past_later_waits() {
        let mut record = notice(Some(pending("Your child Run **work-5** needs input.")));
        record.hear_pending();
        assert_eq!(
            record.heard.as_deref(),
            Some("input_required:epoch:1:attention-2")
        );
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:1"));
        assert_eq!(record.pending, None);

        let mut turn = pending("Your child Run **work-5** finished a turn.");
        turn.marker = "turn_completed:epoch:2".into();
        turn.outcome = ChildOutcomeV1::TurnCompleted;
        record.pending = Some(turn);
        record.hear_pending();
        assert_eq!(record.heard.as_deref(), Some("turn_completed:epoch:2"));
        assert_eq!(record.heard_turn.as_deref(), Some("turn_completed:epoch:2"));
    }
}
