//! Read-only search over retained Chat prompts and agent replies on this
//! backend (#3270).
//!
//! Searches only the `(interactionSessionId, agentId)` pairs the caller asks
//! for and verifies each against the durable binding in SQLite, never
//! starting, waking, or sending input to any agent.

use dure_app::AgentTimelineSearchRequestV1;
use serde_json::{Value, json};

use crate::ServiceState;
use crate::agent_conversation_api::AgentConversationApiErrorV1;

pub(super) const OPERATION: &str = "agent_conversation.search";

/// Room the response envelope keeps beside the hits.
const RESPONSE_ENVELOPE_BYTES: u64 = 64 * 1024;

pub(super) async fn search(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, AgentConversationApiErrorV1> {
    let request: AgentTimelineSearchRequestV1 = serde_json::from_value(body.clone())
        .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;
    request
        .validate()
        .map_err(|_| AgentConversationApiErrorV1::RequestInvalid)?;

    let mut result = state
        .store
        .search_agent_timelines(&request)
        .await
        .map_err(|error| match error {
            dure_app::DomainStoreErrorV1::InvalidRecord { .. } => {
                AgentConversationApiErrorV1::RequestInvalid
            }
            _ => AgentConversationApiErrorV1::StoreFailed,
        })?;

    // Guarantee the response fits the backend wire envelope even with heavy
    // JSON escaping by trimming tail hits and marking `truncated = true`.
    let max_bytes = crate::MAX_RESPONSE_BYTES.saturating_sub(RESPONSE_ENVELOPE_BYTES);
    loop {
        let payload = json!({
            "schemaVersion": result.schema_version,
            "hits": result.hits,
            "truncated": result.truncated,
            "incompleteSessionIds": result.incomplete_session_ids,
            "unsearchedSessionIds": result.unsearched_session_ids,
        });
        let encoded =
            serde_json::to_vec(&payload).map_err(|_| AgentConversationApiErrorV1::StoreFailed)?;
        if encoded.len() as u64 <= max_bytes || result.hits.is_empty() {
            return Ok(payload);
        }
        result.hits.pop();
        result.truncated = true;
    }
}
