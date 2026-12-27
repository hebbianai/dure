//! A person's Stop of a running turn, which a timeline keeps in that turn as
//! [`AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1`] evidence when it is asked
//! (#3633).
//!
//! A Stop is the provider's to carry out: it ends the turn as canceled. A
//! provider that froze, or ended first, never does, and nothing else showed
//! that the person had asked: the replacement of its runtime ended the turn
//! as cut off and gave its messages again. With this row the replacement
//! ends the turn as stopped, and nothing joins the turn meanwhile: what the
//! person sends after a Stop is for a turn of its own.
//!
//! It is evidence rather than a body of its own, so a reader that does not
//! know it leaves it out.

use super::AgentTimelineItemBodyV1;

/// The namespace of what Dure itself records of a turn, as no provider's.
pub const AGENT_DURE_EVIDENCE_NAMESPACE_V1: &str = "dure";

/// The evidence kind of a Stop the person asked of a running turn.
pub const AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1: &str = "turn_stop_asked";

/// The evidence body of an asked Stop. It says nothing more: the row's turn
/// is the turn that was asked to stop.
#[must_use]
pub fn turn_stop_asked_evidence() -> AgentTimelineItemBodyV1 {
    AgentTimelineItemBodyV1::ProviderEvidence {
        namespace: AGENT_DURE_EVIDENCE_NAMESPACE_V1.to_owned(),
        kind: AGENT_TURN_STOP_ASKED_EVIDENCE_KIND_V1.to_owned(),
        value: serde_json::Value::Object(serde_json::Map::new()),
    }
}
