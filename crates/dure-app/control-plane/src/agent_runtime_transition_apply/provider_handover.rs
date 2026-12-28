//! Reads the conversation an Agent moved to another provider had, for what
//! [`handover`] tells that provider (#2857).

use dure_agent_transcripts::handover::{self, MESSAGES};
use dure_app::{
    AgentInteractionBindingV1, AgentRuntimeSelectionV1, AgentTimelineCursorV1,
    AgentTimelineItemBodyV1, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineRowV1, AgentTimelineStore as _,
    MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
};
use dure_provider_profile::transcript;

use super::ServiceState;

/// The pages of the conversation it reads back for the person's messages.
const PAGES: usize = 4;

/// The handover of the conversation `binding` now continues on its new
/// provider, read from its rows, the earlier provider's and any after them.
/// `None` when they can't be read: the move stands, and the new provider is
/// pointed to the transcript alone.
pub(super) async fn read(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<Vec<AgentTimelineItemBodyV1>> {
    let mut rows: Vec<AgentTimelineRowV1> = Vec::new();
    let mut cursor = None;
    for _ in 0..PAGES {
        let read = state
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: if cursor.is_some() {
                    AgentTimelineReadDirectionV1::Before
                } else {
                    AgentTimelineReadDirectionV1::Tail
                },
                cursor: cursor.clone(),
                limit: MAX_AGENT_TIMELINE_PAGE_ITEMS_V1,
            })
            .await
            .ok()?;
        let AgentTimelineReadV1::Page { page } = read else {
            return None;
        };
        if page.binding.runtime != binding.runtime {
            return None;
        }
        let first: Option<AgentTimelineCursorV1> = page.rows.first().map(|row| row.cursor.clone());
        let more = page.has_more;
        rows.splice(0..0, page.rows);
        let messages = rows
            .iter()
            .filter(|row| handover::person_message(&row.item.body).is_some())
            .count();
        if !more || messages >= MESSAGES {
            break;
        }
        match first {
            Some(first) => cursor = Some(first),
            None => break,
        }
    }
    Some(rows.into_iter().map(|row| row.item.body).collect())
}

/// The same of the terminal conversation `source` had, from its provider's
/// transcript. `None` when that can't be read or holds nothing.
pub(super) async fn read_terminal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    conversation: &str,
) -> Option<Vec<AgentTimelineItemBodyV1>> {
    let roots = crate::agent_runtime_native_io::native_transcript_roots(state, source)
        .await
        .ok()?;
    let provider = source.provider_id.as_str().to_owned();
    let conversation = conversation.to_owned();
    let activity = tokio::task::spawn_blocking(move || {
        transcript::read_roots_activity(&roots, &provider, &conversation)
    })
    .await
    .ok()?
    .ok()?;
    let bodies = handover::transcript_bodies(activity);
    (!bodies.is_empty()).then_some(bodies)
}
